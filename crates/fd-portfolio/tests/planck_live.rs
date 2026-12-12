use fd_portfolio::execution::{
    planck_session::PlanckSession,
    planck_v4::{decode, Liquidity, Report},
    AcceptedOrder, ExecutionAdapter, FillReport,
};
use fd_portfolio::{Book, BookError};
use fd_types::{Side, Trade, TradeId};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

const PRICE: i32 = 10004;
const TIMEOUT: Duration = Duration::from_secs(2);

fn read_report(socket: &mut TcpStream) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Planck report timeout",
            ));
        }
        socket.set_read_timeout(Some(remaining))?;

        let mut header = [0; 4];
        socket.read_exact(&mut header)?;
        let length = usize::from(u16::from_le_bytes([header[0], header[1]]));
        if !(4..=48).contains(&length) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid frame length",
            ));
        }

        let mut frame = vec![0; length];
        frame[..4].copy_from_slice(&header);
        if length > 4 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Planck body timeout",
                ));
            }
            socket.set_read_timeout(Some(remaining))?;
            socket.read_exact(&mut frame[4..])?;
        }
        if frame != [4, 0, 0x04, 0] {
            return Ok(frame);
        }
    }
}

fn login(address: SocketAddr, client_id: u32) -> io::Result<TcpStream> {
    let mut socket = TcpStream::connect_timeout(&address, TIMEOUT)?;
    socket.set_nodelay(true)?;
    socket.set_write_timeout(Some(TIMEOUT))?;

    let mut request = [0; 40];
    request[..4].copy_from_slice(&[40, 0, 0x01, 0]);
    request[4..6].copy_from_slice(&4_u16.to_le_bytes());
    request[8..12].copy_from_slice(&client_id.to_le_bytes());
    socket.write_all(&request)?;
    Ok(socket)
}

fn send_order(
    socket: &mut TcpStream,
    side: Side,
    quantity: u32,
    client_order_id: u64,
) -> io::Result<()> {
    let mut request = [0; 32];
    request[..4].copy_from_slice(&[32, 0, 0x10, 0]);
    request[4..6].copy_from_slice(&1_u16.to_le_bytes());
    request[6] = match side {
        Side::Buy => 0,
        Side::Sell => 1,
    };
    request[8..16].copy_from_slice(&client_order_id.to_le_bytes());
    request[16..20].copy_from_slice(&PRICE.to_le_bytes());
    request[20..24].copy_from_slice(&quantity.to_le_bytes());
    socket.write_all(&request)
}

fn fixture_trade(order: &AcceptedOrder, fill: FillReport, ns: u64) -> Result<Trade, BookError> {
    let ns =
        i64::try_from(ns).map_err(|_| BookError::Economics("invalid Planck timestamp".into()))?;
    Ok(Trade {
        id: TradeId::new(),
        instrument: order.instrument.clone(),
        side: order.side,
        quantity: f64::from(fill.quantity),
        price: f64::from(fill.price_ticks),
        cash: 0.0,
        ts: chrono::DateTime::from_timestamp_nanos(ns),
        trader: fill.order.client_id.to_string(),
        book: order.book.clone(),
    })
}

fn hold_until_venue_stops(
    clients: &mut [(TcpStream, PlanckSession, fd_portfolio::execution::OrderKey)],
) -> io::Result<()> {
    const HEARTBEAT: [u8; 4] = [4, 0, 0x04, 0];
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut closed = [false; 2];
    let mut frame_offsets = [0; 2];
    let mut next_heartbeat = Instant::now();

    for (socket, _, _) in clients.iter_mut() {
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;
    }

    while Instant::now() < deadline && closed.contains(&false) {
        let send_heartbeat = Instant::now() >= next_heartbeat;
        for (index, (socket, _, _)) in clients.iter_mut().enumerate() {
            if closed[index] {
                continue;
            }

            let mut data = [0; 256];
            match socket.read(&mut data) {
                Ok(0) => {
                    if frame_offsets[index] != 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "Planck closed mid-frame",
                        ));
                    }
                    closed[index] = true;
                    continue;
                }
                Ok(count) => {
                    for &byte in &data[..count] {
                        let offset = &mut frame_offsets[index];
                        if byte != HEARTBEAT[*offset] {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "unexpected Planck report after workload completion",
                            ));
                        }
                        *offset = (*offset + 1) % HEARTBEAT.len();
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => return Err(error),
            }

            if send_heartbeat {
                if let Err(error) = socket.write_all(&HEARTBEAT) {
                    if error.kind() != io::ErrorKind::BrokenPipe {
                        return Err(error);
                    }
                    // A FIN can arrive between the read and write. Let read observe EOF.
                }
            }
        }

        if send_heartbeat {
            next_heartbeat = Instant::now() + Duration::from_millis(500);
        }
    }

    if closed.contains(&false) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "Planck did not close both sessions before the hold deadline",
        ));
    }
    Ok(())
}

#[test]
#[ignore = "requires an isolated, fresh Planck v4 process and PLANCK_TEST_ADDR"]
fn live_two_client_partial_fill() {
    let address: SocketAddr = std::env::var("PLANCK_TEST_ADDR")
        .expect("set PLANCK_TEST_ADDR to the local test venue")
        .parse()
        .expect("expected an IP address and port");
    let mut adapter = ExecutionAdapter::default();
    let mut book = Book::new();
    let mut clients = Vec::new();

    for (client_id, side, name, quantity) in [
        (1001, Side::Sell, "SELLER", 10),
        (1000, Side::Buy, "BUYER", 4),
    ] {
        let mut socket = login(address, client_id).unwrap();
        let login_frame = read_report(&mut socket).unwrap();
        let Report::LoginAccepted { epoch, .. } = decode(&login_frame, client_id, None).unwrap()
        else {
            panic!("expected login acceptance");
        };

        let mut session = PlanckSession::new(client_id);
        session
            .on_frame(&login_frame, &mut adapter, &mut book, fixture_trade)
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
        send_order(&mut socket, side, quantity, 1).unwrap();

        let accepted_frame = read_report(&mut socket).unwrap();
        let Report::OrderAccepted { order, .. } =
            decode(&accepted_frame, client_id, Some(epoch)).unwrap()
        else {
            panic!("expected order acceptance");
        };
        session
            .on_frame(&accepted_frame, &mut adapter, &mut book, fixture_trade)
            .unwrap();
        clients.push((socket, session, order));
    }

    let mut match_ids = Vec::new();
    for ((socket, session, order), (expected_leaves, expected_liquidity)) in clients
        .iter_mut()
        .zip([(6, Liquidity::Maker), (0, Liquidity::Taker)])
    {
        let frame = read_report(socket).unwrap();
        let Report::Executed {
            fill, liquidity, ..
        } = decode(&frame, order.client_id, Some(order.epoch)).unwrap()
        else {
            panic!("expected execution report");
        };

        assert_eq!(fill.order, *order);
        assert_eq!(fill.price_ticks, PRICE);
        assert_eq!(fill.quantity, 4);
        assert_eq!(liquidity, expected_liquidity);
        match_ids.push(fill.match_id);

        assert!(!session
            .on_frame(&frame, &mut adapter, &mut book, fixture_trade)
            .unwrap()
            .is_empty());
        assert_eq!(adapter.remaining(*order), Some(expected_leaves));
        assert!(session
            .on_frame(&frame, &mut adapter, &mut book, |_, _, _| {
                panic!("replayed fill was converted")
            })
            .unwrap()
            .is_empty());
    }

    assert_ne!(match_ids[0], 0);
    assert_eq!(match_ids[0], match_ids[1]);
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

    if let Some(ready_path) = std::env::var_os("PLANCK_TEST_READY_FILE") {
        let seller_order_id = clients[0].2.order_id;
        let ready_path = std::path::PathBuf::from(ready_path);
        let mut pending_path = ready_path.as_os_str().to_os_string();
        pending_path.push(".pending");
        let pending_path = std::path::PathBuf::from(pending_path);

        assert!(!ready_path.exists(), "readiness file already exists");
        {
            let mut ready = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&pending_path)
                .expect("create pending readiness file");
            writeln!(
                ready,
                "instrument_id,order_id,side,price_ticks,remaining_quantity\n\
                 1,{seller_order_id},SELL,{PRICE},6"
            )
            .expect("write expected book");
        }
        std::fs::rename(&pending_path, &ready_path).expect("publish expected book");
        if let Some(gate) = std::env::var_os("PLANCK_TEST_FILL_GATE") {
            let gate = std::path::PathBuf::from(gate);
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut heartbeat_at = Instant::now();
            while !gate.is_file() {
                assert!(Instant::now() < deadline, "fill gate did not open");
                if Instant::now() >= heartbeat_at {
                    for (socket, _, _) in &mut clients {
                        socket.write_all(&[4, 0, 0x04, 0]).unwrap();
                    }
                    heartbeat_at = Instant::now() + Duration::from_millis(500);
                }
                std::thread::sleep(Duration::from_millis(25));
            }

            let (socket, session, order) = &mut clients[1];
            session
                .register_intent(
                    2,
                    AcceptedOrder {
                        instrument: "TEST".into(),
                        book: "BUYER".into(),
                        side: Side::Buy,
                        quantity: 2,
                    },
                )
                .unwrap();
            send_order(socket, Side::Buy, 2, 2).unwrap();

            let frame = read_report(socket).unwrap();
            let Report::OrderAccepted {
                client_order_id: 2,
                order: new_order,
                ..
            } = decode(&frame, order.client_id, Some(order.epoch)).unwrap()
            else {
                panic!("expected acceptance for the second buy");
            };
            session
                .on_frame(&frame, &mut adapter, &mut book, fixture_trade)
                .unwrap();
            *order = new_order;

            let mut new_match = None;
            for ((socket, session, order), (leaves, expected_liquidity)) in clients
                .iter_mut()
                .zip([(4, Liquidity::Maker), (0, Liquidity::Taker)])
            {
                let frame = read_report(socket).unwrap();
                let Report::Executed {
                    fill, liquidity, ..
                } = decode(&frame, order.client_id, Some(order.epoch)).unwrap()
                else {
                    panic!("expected the second execution report");
                };
                assert_eq!(fill.order, *order);
                assert_eq!(fill.quantity, 2);
                assert_eq!(fill.leaves, leaves);
                assert_eq!(fill.price_ticks, PRICE);
                assert_eq!(liquidity, expected_liquidity);
                assert_ne!(fill.match_id, 0);
                assert_ne!(fill.match_id, match_ids[0]);
                assert_eq!(*new_match.get_or_insert(fill.match_id), fill.match_id);

                assert!(!session
                    .on_frame(&frame, &mut adapter, &mut book, fixture_trade)
                    .unwrap()
                    .is_empty());
                assert!(session
                    .on_frame(&frame, &mut adapter, &mut book, |_, _, _| {
                        panic!("replayed second fill was converted")
                    })
                    .unwrap()
                    .is_empty());
                assert_eq!(adapter.remaining(*order), Some(leaves));
            }

            assert_eq!(
                book.position_for(&"TEST".into(), "SELLER")
                    .unwrap()
                    .net_quantity,
                -6.0
            );
            assert_eq!(
                book.position_for(&"TEST".into(), "BUYER")
                    .unwrap()
                    .net_quantity,
                6.0
            );
            assert_eq!(book.trades().len(), 4);

            let final_path = gate.with_extension("csv");
            let pending_path = final_path.with_extension("pending");
            {
                let mut output = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&pending_path)
                    .unwrap();
                writeln!(
                    output,
                    "instrument_id,order_id,side,price_ticks,remaining_quantity\n1,{seller_order_id},SELL,{PRICE},4"
                ).unwrap();
            }
            std::fs::rename(pending_path, final_path).unwrap();
        }

        hold_until_venue_stops(&mut clients).expect("hold both sessions until venue shutdown");
    }
}
