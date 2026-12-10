//! Connect a fresh Planck order-entry session to the execution adapter.

use super::planck_v4::{decode, DecodeError, Report};
use super::{AcceptedOrder, ExecutionAdapter, ExecutionError, FillReport, OrderKey};
use crate::{Book, BookError};
use fd_types::{PositionEvent, Trade};
use std::collections::HashMap;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error(transparent)]
    Execution(#[from] ExecutionError),
    #[error("expected one fresh Planck login; reconnect and replay are not implemented")]
    UnexpectedLogin,
    #[error("Planck session is not logged in")]
    NotLoggedIn,
    #[error("client order IDs must increase and order quantity must be positive")]
    InvalidIntent,
    #[error("acceptance references unknown client order ID {0}")]
    UnknownIntent(u64),
    #[error("acceptance conflicts with an existing venue order mapping")]
    ConflictingAcceptance,
    #[error("report order does not belong to this session")]
    WrongSession,
}

struct Intent {
    order: AcceptedOrder,
    accepted_as: Option<OrderKey>,
}

pub struct PlanckSession {
    client_id: u32,
    epoch: Option<u64>,
    last_intent: u64,
    intents: HashMap<u64, Intent>,
    client_order_ids: HashMap<OrderKey, u64>,
}

impl PlanckSession {
    pub fn new(client_id: u32) -> Self {
        Self {
            client_id,
            epoch: None,
            last_intent: 0,
            intents: HashMap::new(),
            client_order_ids: HashMap::new(),
        }
    }

    /// Register the intent before sending its NewOrder frame.
    pub fn register_intent(
        &mut self,
        client_order_id: u64,
        order: AcceptedOrder,
    ) -> Result<(), SessionError> {
        self.epoch.ok_or(SessionError::NotLoggedIn)?;
        if client_order_id <= self.last_intent || order.quantity == 0 {
            return Err(SessionError::InvalidIntent);
        }
        self.intents.insert(
            client_order_id,
            Intent {
                order,
                accepted_as: None,
            },
        );
        self.last_intent = client_order_id;
        Ok(())
    }

    pub fn on_frame(
        &mut self,
        frame: &[u8],
        adapter: &mut ExecutionAdapter,
        book: &mut Book,
        to_trade: impl FnOnce(&AcceptedOrder, FillReport, u64) -> Result<Trade, BookError>,
    ) -> Result<Vec<PositionEvent>, SessionError> {
        let report = decode(frame, self.client_id, self.epoch)?;
        match report {
            Report::LoginAccepted {
                epoch,
                next_report,
                live_from,
                last_client_order_id,
                ..
            } => {
                if self.epoch.is_some()
                    || epoch == 0
                    || next_report != 1
                    || live_from != 1
                    || last_client_order_id != 0
                {
                    return Err(SessionError::UnexpectedLogin);
                }
                self.epoch = Some(epoch);
            }
            Report::Heartbeat => {}
            Report::OrderAccepted {
                client_order_id,
                order,
                ..
            } => {
                let intent = self
                    .intents
                    .get_mut(&client_order_id)
                    .ok_or(SessionError::UnknownIntent(client_order_id))?;
                if intent.accepted_as.is_some_and(|existing| existing != order)
                    || self
                        .client_order_ids
                        .get(&order)
                        .is_some_and(|existing| *existing != client_order_id)
                {
                    return Err(SessionError::ConflictingAcceptance);
                }

                adapter.accept(order, intent.order.clone())?;
                intent.accepted_as = Some(order);
                self.client_order_ids.insert(order, client_order_id);
            }
            Report::Executed {
                fill, timestamp_ns, ..
            } => {
                if !self.client_order_ids.contains_key(&fill.order) {
                    return Err(SessionError::WrongSession);
                }
                return Ok(adapter.apply_fill(book, fill, |order, fill| {
                    to_trade(order, fill, timestamp_ns)
                })?);
            }
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fd_types::{Side, TradeId};

    #[test]
    fn routes_two_clients_with_the_same_client_order_id_and_match_id() {
        let mut adapter = ExecutionAdapter::default();
        let mut book = Book::new();
        let mut login = [0_u8; 40];
        login[..4].copy_from_slice(&[40, 0, 0x02, 0]);
        login[8..16].copy_from_slice(&9_u64.to_le_bytes());
        login[16..24].copy_from_slice(&1_u64.to_le_bytes());
        login[24..32].copy_from_slice(&1_u64.to_le_bytes());

        for (client_id, order_id, side, name, quantity, leaves, liquidity) in [
            (1001, 10_u64, Side::Sell, "SELLER", 10, 6_u32, 0),
            (1000, 11_u64, Side::Buy, "BUYER", 4, 0_u32, 1),
        ] {
            let mut session = PlanckSession::new(client_id);
            let no_trade =
                |_: &AcceptedOrder, _: FillReport, _: u64| panic!("unexpected trade conversion");

            session
                .on_frame(&login, &mut adapter, &mut book, no_trade)
                .unwrap();
            session
                .register_intent(
                    1,
                    AcceptedOrder {
                        instrument: "TEST".into(),
                        book: name.into(),
                        side,
                        quantity,
                    },
                )
                .unwrap();

            let mut accepted = [0_u8; 32];
            accepted[..4].copy_from_slice(&[32, 0, 0x20, 0]);
            accepted[8..16].copy_from_slice(&1_u64.to_le_bytes());
            accepted[16..24].copy_from_slice(&order_id.to_le_bytes());
            session
                .on_frame(&accepted, &mut adapter, &mut book, no_trade)
                .unwrap();

            let mut fill = [0_u8; 48];
            fill[..5].copy_from_slice(&[48, 0, 0x22, 0, liquidity]);
            fill[8..16].copy_from_slice(&order_id.to_le_bytes());
            fill[16..24].copy_from_slice(&42_u64.to_le_bytes());
            fill[24..28].copy_from_slice(&10004_i32.to_le_bytes());
            fill[28..32].copy_from_slice(&4_u32.to_le_bytes());
            fill[32..36].copy_from_slice(&leaves.to_le_bytes());
            fill[40..48].copy_from_slice(&123_u64.to_le_bytes());

            let events = session
                .on_frame(&fill, &mut adapter, &mut book, |order, fill, ts| {
                    assert_eq!(ts, 123);
                    Ok(Trade {
                        id: TradeId::new(),
                        instrument: order.instrument.clone(),
                        side: order.side,
                        quantity: f64::from(fill.quantity),
                        price: f64::from(fill.price_ticks),
                        cash: 0.0,
                        ts: chrono::Utc::now(),
                        trader: client_id.to_string(),
                        book: order.book.clone(),
                    })
                })
                .unwrap();
            assert!(!events.is_empty());
            assert!(session
                .on_frame(&fill, &mut adapter, &mut book, no_trade)
                .unwrap()
                .is_empty());
            assert_eq!(
                adapter.remaining(OrderKey {
                    epoch: 9,
                    client_id,
                    order_id
                }),
                Some(leaves)
            );
        }

        assert_eq!(
            book.position_for(&"TEST".into(), "SELLER")
                .unwrap()
                .net_quantity,
            -4.0
        );
        assert_eq!(
            book.position_for(&"TEST".into(), "BUYER")
                .unwrap()
                .net_quantity,
            4.0
        );
        assert_eq!(book.trades().len(), 2);
    }
}
