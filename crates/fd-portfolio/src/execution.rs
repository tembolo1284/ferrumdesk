//! Apply decoded venue fills to the portfolio once per execution.

pub mod planck_v4;
pub mod planck_session;

use crate::{Book, BookError};
use fd_types::{InstrumentId, PositionEvent, Side, Trade};
use std::collections::HashMap;

/// A venue order within a matching-engine epoch and client namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OrderKey {
    pub epoch: u64,
    pub client_id: u32,
    pub order_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedOrder {
    pub instrument: InstrumentId,
    pub book: String,
    pub side: Side,
    pub quantity: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FillReport {
    pub order: OrderKey,
    pub match_id: u64,
    pub price_ticks: i32,
    pub quantity: u32,
    pub leaves: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum ExecutionError {
    #[error("invalid accepted order")]
    InvalidOrder,
    #[error("order key was reused with different acceptance details")]
    ConflictingAcceptance,
    #[error("fill references an unknown order")]
    UnknownOrder,
    #[error("execution key was replayed with different fill details")]
    ConflictingFill,
    #[error("fill quantity or remaining quantity is inconsistent with the order")]
    InvalidFill,
    #[error("converted trade has invalid economics or does not match the order")]
    InvalidTrade,
    #[error(transparent)]
    Book(#[from] BookError),
}

struct LiveOrder {
    accepted: AcceptedOrder,
    remaining: u32,
}

#[derive(Default)]
pub struct ExecutionAdapter {
    orders: HashMap<OrderKey, LiveOrder>,
    fills: HashMap<(OrderKey, u64), FillReport>,
}

impl ExecutionAdapter {
    pub fn accept(&mut self, key: OrderKey, accepted: AcceptedOrder) -> Result<(), ExecutionError> {
        if key.order_id == 0 || accepted.quantity == 0 {
            return Err(ExecutionError::InvalidOrder);
        }
        if let Some(existing) = self.orders.get(&key) {
            return if existing.accepted == accepted {
                Ok(())
            } else {
                Err(ExecutionError::ConflictingAcceptance)
            };
        }

        self.orders.insert(
            key,
            LiveOrder {
                remaining: accepted.quantity,
                accepted,
            },
        );
        Ok(())
    }

    pub fn remaining(&self, key: OrderKey) -> Option<u32> {
        self.orders.get(&key).map(|order| order.remaining)
    }

    /// An identical replay returns an empty event list.
    pub fn apply_fill(
        &mut self,
        book: &mut Book,
        fill: FillReport,
        to_trade: impl FnOnce(&AcceptedOrder, FillReport) -> Result<Trade, BookError>,
    ) -> Result<Vec<PositionEvent>, ExecutionError> {
        let key = (fill.order, fill.match_id);
        if let Some(previous) = self.fills.get(&key) {
            return if *previous == fill {
                Ok(Vec::new())
            } else {
                Err(ExecutionError::ConflictingFill)
            };
        }

        let order = self
            .orders
            .get_mut(&fill.order)
            .ok_or(ExecutionError::UnknownOrder)?;
        if fill.match_id == 0
            || fill.quantity == 0
            || order.remaining.checked_sub(fill.quantity) != Some(fill.leaves)
        {
            return Err(ExecutionError::InvalidFill);
        }

        let trade = to_trade(&order.accepted, fill)?;
        if trade.instrument != order.accepted.instrument
            || trade.book != order.accepted.book
            || trade.side != order.accepted.side
            || !trade.quantity.is_finite()
            || trade.quantity <= 0.0
            || !trade.price.is_finite()
            || !trade.cash.is_finite()
        {
            return Err(ExecutionError::InvalidTrade);
        }

        let events = book.book_trade(trade)?;
        order.remaining = fill.leaves;
        self.fills.insert(key, fill);
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fd_types::TradeId;

    fn fixture_trade(order: &AcceptedOrder, fill: FillReport) -> Result<Trade, BookError> {
        Ok(Trade {
            id: TradeId::new(),
            instrument: order.instrument.clone(),
            side: order.side,
            quantity: f64::from(fill.quantity),
            price: f64::from(fill.price_ticks),
            cash: 0.0,
            ts: chrono::Utc::now(),
            trader: fill.order.client_id.to_string(),
            book: order.book.clone(),
        })
    }

    #[test]
    fn books_both_sides_of_a_partial_fill_and_ignores_replays() {
        let instrument = InstrumentId::from("TEST");
        let seller = OrderKey {
            epoch: 1,
            client_id: 1001,
            order_id: 10,
        };
        let buyer = OrderKey {
            epoch: 1,
            client_id: 1000,
            order_id: 11,
        };
        let mut adapter = ExecutionAdapter::default();
        let mut book = Book::new();

        for (key, side, name, quantity) in [
            (seller, Side::Sell, "SELLER", 10),
            (buyer, Side::Buy, "BUYER", 4),
        ] {
            adapter
                .accept(
                    key,
                    AcceptedOrder {
                        instrument: instrument.clone(),
                        book: name.into(),
                        side,
                        quantity,
                    },
                )
                .unwrap();
        }

        let sell = FillReport {
            order: seller,
            match_id: 42,
            price_ticks: 10004,
            quantity: 4,
            leaves: 6,
        };
        let buy = FillReport {
            order: buyer,
            leaves: 0,
            ..sell
        };

        for fill in [sell, buy] {
            assert!(!adapter
                .apply_fill(&mut book, fill, fixture_trade)
                .unwrap()
                .is_empty());
        }
        for fill in [sell, buy] {
            let events = adapter
                .apply_fill(&mut book, fill, |_, _| {
                    panic!("replayed fill was converted")
                })
                .unwrap();
            assert!(events.is_empty());
        }

        let conflict = FillReport {
            price_ticks: 10005,
            ..sell
        };
        assert!(matches!(
            adapter.apply_fill(&mut book, conflict, fixture_trade),
            Err(ExecutionError::ConflictingFill)
        ));
        assert_eq!(adapter.remaining(seller), Some(6));
        assert_eq!(adapter.remaining(buyer), Some(0));
        assert_eq!(
            book.position_for(&instrument, "SELLER")
                .unwrap()
                .net_quantity,
            -4.0
        );
        assert_eq!(
            book.position_for(&instrument, "BUYER")
                .unwrap()
                .net_quantity,
            4.0
        );
        assert_eq!(book.trades().len(), 2);
    }
}
