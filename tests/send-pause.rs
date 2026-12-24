//! Pausing a sending media with `DirectApi::set_send_paused`.

use std::net::Ipv4Addr;
use std::time::Duration;

use netem::{NetemConfig, Probability, RandomLoss};
use str0m::bwe::Bitrate;
use str0m::media::{Direction, MediaKind, MediaTime, Mid};
use str0m::rtp::{RawPacket, Ssrc};
use str0m::{Event, RtcError};

mod common;
use common::{Peer, TestRtc, init_crypto_default, init_log, negotiate, progress};

#[test]
fn pause_stops_a_running_probe_and_starts_no_other() -> Result<(), RtcError> {
    let (mut l, mut r, mid) = connect_video()?;

    // Nothing is lost on this path, so an RTX packet is padding. Pause while a probe
    // is sending it.
    let rtx = l.direct_api().stream_tx_by_mid(mid, None).unwrap().rtx();
    while !sent_rtp(&l).any(|ssrc| Some(ssrc) == rtx) {
        assert!(l.duration() < Duration::from_secs(20));
        write_frame(&mut l, mid);
        run(&mut l, &mut r, 33)?;
    }
    pause(&mut l, mid);
    run(&mut l, &mut r, 1000)?;
    assert_eq!(sent_rtp(&l).count(), 0);

    // A higher target asks for a new probe.
    l.bwe().set_bitrate(Bitrate::ZERO, Bitrate::mbps(50));
    run(&mut l, &mut r, 10_000)?;
    assert_eq!(sent_rtp(&l).count(), 0);
    let is_probe = |e: &Event| matches!(e, Event::Probe(_));
    assert!(!l.events.iter().any(|(_, e)| is_probe(e)));

    Ok(())
}

#[test]
fn pause_drops_queued_media_and_resends_until_resumed() -> Result<(), RtcError> {
    let (mut l, mut r, mid) = connect_video()?;
    write_frame(&mut l, mid);
    run(&mut l, &mut r, 500)?;

    // The NACK for the lost frame arrives after the pause, and the last frame is still queued.
    r.set_netem(NetemConfig::new().loss(RandomLoss::new(Probability::ONE)));
    write_frame(&mut l, mid);
    run(&mut l, &mut r, 50)?;
    r.set_netem(NetemConfig::new());
    write_frame(&mut l, mid);
    run(&mut l, &mut r, 10)?;
    write_frame(&mut l, mid);
    pause(&mut l, mid);
    run(&mut l, &mut r, 2000)?;
    assert_eq!(sent_rtp(&l).count(), 0);

    r.events.clear();
    assert!(l.direct_api().set_send_paused(mid, false));
    write_frame(&mut l, mid);
    run(&mut l, &mut r, 500)?;
    let is_media = |e: &Event| matches!(e, Event::MediaData(_));
    assert!(r.events.iter().any(|(_, e)| is_media(e)));

    Ok(())
}

fn connect_video() -> Result<(TestRtc, TestRtc, Mid), RtcError> {
    init_log();
    init_crypto_default();

    let mut l = TestRtc::new_with_config(Peer::Left, |c| {
        c.enable_bwe(Some(Bitrate::kbps(500)))
            .enable_raw_packets(true)
    });
    let mut r = TestRtc::new(Peer::Right);
    l.add_host_candidate((Ipv4Addr::new(1, 1, 1, 1), 1000).into());
    r.add_host_candidate((Ipv4Addr::new(2, 2, 2, 2), 2000).into());
    let mid = negotiate(&mut l, &mut r, |change| {
        change.add_media(MediaKind::Video, Direction::SendOnly, None, None, None)
    });
    while !l.is_connected() || !r.is_connected() {
        progress(&mut l, &mut r)?;
    }
    l.last = l.last.max(r.last);
    r.last = l.last;
    l.bwe().set_bitrate(Bitrate::ZERO, Bitrate::mbps(5));
    Ok((l, r, mid))
}

fn sent_rtp(l: &TestRtc) -> impl Iterator<Item = Ssrc> {
    l.events
        .iter()
        .filter_map(|(_, e)| match e.as_raw_packet()? {
            RawPacket::RtpTx(header, _) => Some(header.ssrc),
            _ => None,
        })
}

fn write_frame(l: &mut TestRtc, mid: Mid) {
    let pt = l.params_vp8().pt();
    let now = l.last;
    let time = MediaTime::from(l.duration());
    // The first byte marks a VP8 key frame.
    let mut frame = vec![0; 3000];
    frame[0] = 0x10;
    l.writer(mid).unwrap().write(pt, now, time, frame).unwrap();
}

fn run(l: &mut TestRtc, r: &mut TestRtc, millis: u64) -> Result<(), RtcError> {
    let end = l.last + Duration::from_millis(millis);
    while l.last < end {
        progress(l, r)?;
    }
    Ok(())
}

fn pause(l: &mut TestRtc, mid: Mid) {
    assert!(l.direct_api().set_send_paused(mid, true));
    l.events.clear();
}
