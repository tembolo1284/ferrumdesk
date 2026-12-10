//! Decode complete Planck v4 order-entry frames.

use super::{FillReport, OrderKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liquidity {
    Maker,
    Taker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    LoginAccepted {
        session_id: u16,
        idle_timeout_ms: u16,
        epoch: u64,
        next_report: u64,
        live_from: u64,
        last_client_order_id: u64,
    },
    Heartbeat,
    OrderAccepted {
        client_order_id: u64,
        order: OrderKey,
        timestamp_ns: u64,
    },
    Executed {
        fill: FillReport,
        liquidity: Liquidity,
        timestamp_ns: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    #[error("invalid Planck frame length")]
    Length,
    #[error("nonzero reserved bytes in Planck frame")]
    Reserved,
    #[error("unsupported Planck report type {0:#04x}")]
    Unsupported(u8),
    #[error("invalid Planck liquidity flag {0}")]
    Liquidity(u8),
    #[error("order report received before the session epoch was established")]
    MissingEpoch,
}

/// `epoch` comes from LoginAccepted. `client_id` is the ID used to log in,
/// distinct from the session ID assigned by the venue.
pub fn decode(frame: &[u8], client_id: u32, epoch: Option<u64>) -> Result<Report, DecodeError> {
    let [len_low, len_high, kind, reserved, ..] = frame else {
        return Err(DecodeError::Length);
    };
    if usize::from(u16::from_le_bytes([*len_low, *len_high])) != frame.len() {
        return Err(DecodeError::Length);
    }
    if *reserved != 0 {
        return Err(DecodeError::Reserved);
    }

    let expected_len = match *kind {
        0x02 => 40,
        0x04 => 4,
        0x20 => 32,
        0x22 => 48,
        other => return Err(DecodeError::Unsupported(other)),
    };
    if frame.len() != expected_len {
        return Err(DecodeError::Length);
    }

    let order_key = |order_id| {
        Ok(OrderKey {
            epoch: epoch.ok_or(DecodeError::MissingEpoch)?,
            client_id,
            order_id,
        })
    };

    match *kind {
        0x02 => Ok(Report::LoginAccepted {
            session_id: u16::from_le_bytes(bytes(frame, 4)),
            idle_timeout_ms: u16::from_le_bytes(bytes(frame, 6)),
            epoch: u64::from_le_bytes(bytes(frame, 8)),
            next_report: u64::from_le_bytes(bytes(frame, 16)),
            live_from: u64::from_le_bytes(bytes(frame, 24)),
            last_client_order_id: u64::from_le_bytes(bytes(frame, 32)),
        }),
        0x04 => Ok(Report::Heartbeat),
        0x20 => {
            if frame[4..8] != [0; 4] {
                return Err(DecodeError::Reserved);
            }
            Ok(Report::OrderAccepted {
                client_order_id: u64::from_le_bytes(bytes(frame, 8)),
                order: order_key(u64::from_le_bytes(bytes(frame, 16)))?,
                timestamp_ns: u64::from_le_bytes(bytes(frame, 24)),
            })
        }
        0x22 => {
            if frame[5..8] != [0; 3] || frame[36..40] != [0; 4] {
                return Err(DecodeError::Reserved);
            }
            let liquidity = match frame[4] {
                0 => Liquidity::Maker,
                1 => Liquidity::Taker,
                other => return Err(DecodeError::Liquidity(other)),
            };
            Ok(Report::Executed {
                fill: FillReport {
                    order: order_key(u64::from_le_bytes(bytes(frame, 8)))?,
                    match_id: u64::from_le_bytes(bytes(frame, 16)),
                    price_ticks: i32::from_le_bytes(bytes(frame, 24)),
                    quantity: u32::from_le_bytes(bytes(frame, 28)),
                    leaves: u32::from_le_bytes(bytes(frame, 32)),
                },
                liquidity,
                timestamp_ns: u64::from_le_bytes(bytes(frame, 40)),
            })
        }
        _ => unreachable!("validated report type"),
    }
}

/// The frame type and exact length are validated before reading any field.
fn bytes<const N: usize>(frame: &[u8], offset: usize) -> [u8; N] {
    frame[offset..offset + N]
        .try_into()
        .expect("validated field width")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_acceptance_for_the_authenticated_client() {
        let mut frame = [0_u8; 32];
        frame[..4].copy_from_slice(&[32, 0, 0x20, 0]);
        frame[8..16].copy_from_slice(&7_u64.to_le_bytes());
        frame[16..24].copy_from_slice(&10_u64.to_le_bytes());
        frame[24..32].copy_from_slice(&123_u64.to_le_bytes());

        assert_eq!(
            decode(&frame, 1001, Some(9)),
            Ok(Report::OrderAccepted {
                client_order_id: 7,
                order: OrderKey {
                    epoch: 9,
                    client_id: 1001,
                    order_id: 10
                },
                timestamp_ns: 123,
            }),
        );
        assert_eq!(decode(&frame, 1001, None), Err(DecodeError::MissingEpoch));
    }

    #[test]
    fn decodes_partial_fill_and_rejects_bad_frames() {
        let mut frame = [0_u8; 48];
        frame[..4].copy_from_slice(&[48, 0, 0x22, 0]);
        frame[8..16].copy_from_slice(&10_u64.to_le_bytes());
        frame[16..24].copy_from_slice(&42_u64.to_le_bytes());
        frame[24..28].copy_from_slice(&10004_i32.to_le_bytes());
        frame[28..32].copy_from_slice(&4_u32.to_le_bytes());
        frame[32..36].copy_from_slice(&6_u32.to_le_bytes());
        frame[40..48].copy_from_slice(&123_u64.to_le_bytes());

        assert_eq!(
            decode(&frame, 1001, Some(9)),
            Ok(Report::Executed {
                fill: FillReport {
                    order: OrderKey {
                        epoch: 9,
                        client_id: 1001,
                        order_id: 10
                    },
                    match_id: 42,
                    price_ticks: 10004,
                    quantity: 4,
                    leaves: 6,
                },
                liquidity: Liquidity::Maker,
                timestamp_ns: 123,
            }),
        );
        assert_eq!(
            decode(&frame[..47], 1001, Some(9)),
            Err(DecodeError::Length)
        );
        frame[4] = 2;
        assert_eq!(
            decode(&frame, 1001, Some(9)),
            Err(DecodeError::Liquidity(2))
        );
        frame[36] = 1;
        assert_eq!(decode(&frame, 1001, Some(9)), Err(DecodeError::Reserved));
    }
}
