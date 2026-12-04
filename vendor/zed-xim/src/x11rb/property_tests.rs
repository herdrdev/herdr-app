use super::*;

fn queued_messages(append_during_drain: bool) {
    // Run explicitly on an isolated X server, never the user's display.
    let display =
        std::env::var("XIM_TEST_DISPLAY").expect("set XIM_TEST_DISPLAY to a private display");
    let (conn, screen) = x11rb::connect(Some(&display)).unwrap();
    let window = conn.generate_id().unwrap();
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        conn.setup().roots[screen].root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &Default::default(),
    )
    .unwrap()
    .check()
    .unwrap();
    let atom = conn
        .intern_atom(false, b"_HERDR_XIM_DRAIN_TEST")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    conn.change_property8(
        PropMode::REPLACE,
        window,
        atom,
        AtomEnum::STRING,
        b"AAAABBBB",
    )
    .unwrap()
    .check()
    .unwrap();
    let first = conn
        .get_property(true, window, atom, AtomEnum::ANY, 0, 1)
        .unwrap()
        .reply()
        .unwrap();
    assert_eq!(first.value, b"AAAA");
    assert_eq!(first.bytes_after, 4);
    if append_during_drain {
        // Deterministically interleave the server's append between the two reads.
        conn.change_property8(PropMode::APPEND, window, atom, AtomEnum::STRING, b"CCCC")
            .unwrap()
            .check()
            .unwrap();
    }
    restore_property_tail(&conn, window, atom, 4).unwrap();
    let remaining = conn
        .get_property(false, window, atom, AtomEnum::ANY, 0, u32::MAX)
        .unwrap()
        .reply()
        .unwrap();
    std::println!(
        "remaining property: {}",
        String::from_utf8_lossy(&remaining.value)
    );
    let expected: &[u8] = if append_during_drain {
        b"BBBBCCCC"
    } else {
        b"BBBB"
    };
    assert_eq!(remaining.value, expected);
    // Each queued notification must still retrieve exactly its own message.
    for message in expected.chunks_exact(4) {
        let next = conn
            .get_property(true, window, atom, AtomEnum::ANY, 0, 1)
            .unwrap()
            .reply()
            .unwrap();
        assert_eq!(next.value, message);
        if next.bytes_after > 0 {
            restore_property_tail(&conn, window, atom, 4).unwrap();
        }
    }
    let empty = conn
        .get_property(false, window, atom, AtomEnum::ANY, 0, u32::MAX)
        .unwrap()
        .reply()
        .unwrap();
    assert_eq!(empty.type_, u32::from(AtomEnum::NONE));
    conn.destroy_window(window).unwrap().check().unwrap();
}

#[test]
#[ignore = "requires an isolated X server via XIM_TEST_DISPLAY"]
fn append_between_property_reads_preserves_each_message_once() {
    queued_messages(true);
}

#[test]
#[ignore = "requires an isolated X server via XIM_TEST_DISPLAY"]
fn reused_property_preserves_queued_fcitx4_replies() {
    queued_messages(false);
}

#[test]
#[ignore = "requires an isolated X server via XIM_TEST_DISPLAY"]
fn spot_property_waits_for_the_peer_and_keeps_the_latest_position() {
    struct Handler;
    impl ClientHandler<X11rbClient<RustConnection>> for Handler {}

    let display = std::env::var("XIM_TEST_DISPLAY").unwrap();
    let (peer, screen) = x11rb::connect(Some(&display)).unwrap();
    let window = peer.generate_id().unwrap();
    peer.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        peer.setup().roots[screen].root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &Default::default(),
    )
    .unwrap()
    .check()
    .unwrap();

    let (conn, _) = x11rb::connect(Some(&display)).unwrap();
    let atom = |name: &[u8]| conn.intern_atom(false, name).unwrap().reply().unwrap().atom;
    let atoms = Atoms::new::<ClientError, _>(|name| Ok(atom(name.as_bytes()))).unwrap();
    let spot_atom = atom(b"_clientHerdrSpot");
    let connect = ClientMessageEvent::new(32, window, atoms.XIM_XCONNECT, [window, 0, 0, 20, 0]);
    let mut client = X11rbClient {
        has_conn: conn,
        server_owner_window: window,
        im_window: x11rb::NONE,
        server_atom: x11rb::NONE,
        atoms,
        transport_max: 20,
        client_window: window,
        im_attributes: Default::default(),
        ic_attributes: [
            (AttributeName::PreeditAttributes, 1),
            (AttributeName::SpotLocation, 2),
        ]
        .iter()
        .copied()
        .collect(),
        sequence: 0,
        buf: Vec::new(),
        spot_atom,
        spot_in_flight: false,
        pending_spot: None,
    };
    assert!(client
        .filter_event(&Event::ClientMessage(connect), &mut Handler)
        .unwrap());
    assert!(
        matches!(peer.wait_for_event().unwrap(), Event::ClientMessage(event) if event.format == 8)
    );

    for x in [11, 22, 33] {
        client
            .set_spot_location(1, 2, xim_parser::Point { x, y: 44 })
            .unwrap();
    }
    for x in [11i16, 33] {
        let Event::ClientMessage(event) = peer.wait_for_event().unwrap() else {
            panic!("expected a notification for the spot property");
        };
        assert_eq!(event.format, 32);
        let [length, atom, ..] = event.data.as_data32();
        assert_eq!(atom, spot_atom);
        // Read the whole property, like older XIM servers without offset tracking.
        let reply = peer
            .get_property(true, window, atom, AtomEnum::ANY, 0, u32::MAX)
            .unwrap()
            .reply()
            .unwrap();
        assert_eq!(reply.value.len(), length as usize);
        let Request::SetIcValues { ic_attributes, .. } = xim_parser::read(&reply.value).unwrap()
        else {
            panic!("expected a spot update");
        };
        assert_eq!(&ic_attributes[0].value[4..6], &x.to_ne_bytes());
        loop {
            let event = client.conn().wait_for_event().unwrap();
            client.filter_event(&event, &mut Handler).unwrap();
            if matches!(event, Event::PropertyNotify(event) if event.atom == spot_atom &&
                event.state == x11rb::protocol::xproto::Property::DELETE)
            {
                break;
            }
        }
    }
    assert!(peer.poll_for_event().unwrap().is_none());
}
