//! SDP parsing/generation with real-world style samples.

use mecofax_sip::Codec;
use mecofax_sip::sdp::{self, OriginState, SessionDescription};
use mecofax_t38::{ErrorCorrection, RateManagement, T38Params};

const ASTERISK_T38_REINVITE: &str = "v=0\r
o=- 1679409284 1679409286 IN IP4 192.168.1.10\r
s=Asterisk\r
c=IN IP4 192.168.1.10\r
t=0 0\r
m=image 4446 udptl t38\r
a=T38FaxVersion:0\r
a=T38MaxBitRate:14400\r
a=T38FaxRateManagement:transferredTCF\r
a=T38FaxMaxDatagram:400\r
a=T38FaxUdpEC:t38UDPRedundancy\r
";

// FRITZ!Box style: non-numeric session id, LF-only line ends, flags with values,
// FEC, max buffer, mixed case attribute names.
const FRITZ_T38: &str = "v=0
o=- 6E8E5F33 6E8E5F34 IN IP4 192.168.178.1
s=-
c=IN IP4 192.168.178.1
t=0 0
m=image 7078 udptl t38
a=T38FaxVersion:3
a=T38MaxBitRate:9600
a=T38FaxFillBitRemoval:0
a=T38FaxTranscodingMMR:0
a=T38FaxTranscodingJBIG:0
a=t38faxratemanagement:transferredTCF
a=T38FaxMaxBuffer:1800
a=T38FaxMaxDatagram:72
a=T38FaxUdpEC:t38UDPFEC
";

const FRITZ_AUDIO_OFFER: &str = "v=0\r
o=user 12345 12345 IN IP4 192.168.178.1\r
s=call\r
c=IN IP4 192.168.178.1\r
t=0 0\r
m=audio 7078 RTP/AVP 9 8 0 18 101\r
a=rtpmap:9 G722/8000\r
a=rtpmap:8 PCMA/8000\r
a=rtpmap:0 PCMU/8000\r
a=rtpmap:18 G729/8000\r
a=fmtp:18 annexb=no\r
a=rtpmap:101 telephone-event/8000\r
a=fmtp:101 0-15\r
a=sendrecv\r
a=ptime:20\r
";

// Offer with both audio and T.38 in the initial INVITE (some gateways), media-level c=.
const AUDIO_AND_T38: &str = "v=0\r
o=gw 1 1 IN IP4 10.1.1.1\r
s=gw\r
t=0 0\r
m=audio 30000 RTP/AVP 0 101\r
c=IN IP4 10.1.1.2\r
a=rtpmap:101 telephone-event/8000\r
m=image 30002 udptl t38\r
c=IN IP4 10.1.1.3\r
a=T38FaxVersion:1\r
a=T38FaxFillBitRemoval\r
a=T38FaxRateManagement:localTCF\r
a=T38FaxUdpEC:t38UDPNoEC\r
";

#[test]
fn parse_asterisk_t38() {
    let s = SessionDescription::parse(ASTERISK_T38_REINVITE).unwrap();
    assert_eq!(s.origin.session_version, "1679409286");
    assert_eq!(s.connection, Some("192.168.1.10".parse().unwrap()));
    assert!(s.audio().is_none());
    let m = s.t38().unwrap();
    assert_eq!(m.port, 4446);
    let p = sdp::parse_t38(m);
    assert_eq!(p.version, 0);
    assert_eq!(p.max_bit_rate, 14400);
    assert_eq!(p.rate_management, RateManagement::TransferredTcf);
    assert_eq!(p.max_datagram, 400);
    assert_eq!(
        p.error_correction,
        ErrorCorrection::Redundancy(sdp::OUR_REDUNDANCY)
    );
    assert!(!p.fill_bit_removal);
    // our answer: version capped at OUR_MAX_T38_VERSION, redundancy, our limits
    let (ours, session) = sdp::t38_answer(&p);
    assert_eq!(ours.version, 0);
    assert_eq!(ours.max_datagram, sdp::OUR_MAX_DATAGRAM);
    assert_eq!(session.max_datagram, 400);
    assert_eq!(session.version, 0);
}

#[test]
fn parse_fritzbox_t38() {
    let s = SessionDescription::parse(FRITZ_T38).unwrap();
    assert_eq!(s.origin.session_id, "6E8E5F33");
    let m = s.t38().unwrap();
    assert_eq!(s.media_addr(m), Some("192.168.178.1".parse().unwrap()));
    let p = sdp::parse_t38(m);
    assert_eq!(p.version, 3);
    assert_eq!(p.max_bit_rate, 9600);
    assert_eq!(p.max_buffer, 1800);
    assert_eq!(p.max_datagram, 72);
    assert!(!p.fill_bit_removal);
    assert!(matches!(p.error_correction, ErrorCorrection::Fec { .. }));
    let (ours, session) = sdp::t38_answer(&p);
    // A FRITZ!Box advertising version 3 gets a version 0 answer: it encodes IFP field
    // types in the 1998 layout regardless of the version it advertises.
    assert_eq!(ours.version, 0);
    assert_eq!(session.version, 0);
    assert_eq!(ours.max_bit_rate, 9600);
    assert!(matches!(ours.error_correction, ErrorCorrection::Fec { .. }));
    assert_eq!(session.max_datagram, 72);
    assert_eq!(session.max_bit_rate, 9600);
}

/// The FRITZ!Box offers both redundancy and FEC; we pick FEC (as Asterisk/spandsp do, which
/// a FRITZ!Box accepts) and answer with version 0.
#[test]
fn fritzbox_offer_with_two_ec_methods_prefers_fec() {
    let offer = "v=0\r\no=user 16352495 16352496 IN IP4 192.168.0.1\r\ns=call\r\nc=IN IP4 192.168.0.1\r\nt=0 0\r\nm=image 7080 udptl t38\r\na=T38FaxVersion:1\r\na=T38MaxBitRate:14400\r\na=T38FaxTranscodingMMR\r\na=T38FaxTranscodingJBIG\r\na=T38FaxRateManagement:transferredTCF\r\na=T38FaxUdpEC:t38UDPRedundancy\r\na=T38FaxUdpEC:t38UDPFEC\r\na=T38FaxMaxDatagram:512\r\na=sendrecv\r\n";
    let s = SessionDescription::parse(offer).unwrap();
    let p = sdp::parse_t38(s.t38().unwrap());
    assert!(matches!(p.error_correction, ErrorCorrection::Fec { .. }));
    let (ours, session) = sdp::t38_answer(&p);
    assert_eq!(ours.version, 0);
    assert!(matches!(ours.error_correction, ErrorCorrection::Fec { .. }));
    assert!(matches!(session.error_correction, ErrorCorrection::Fec { .. }));
    let media = sdp::t38_media(9, &ours);
    assert_eq!(
        media.attr("T38FaxUdpEC").flatten().map(str::to_ascii_lowercase),
        Some("t38udpfec".to_string())
    );
}

#[test]
fn audio_offer_codec_choice() {
    let s = SessionDescription::parse(FRITZ_AUDIO_OFFER).unwrap();
    let m = s.audio().unwrap();
    assert_eq!(m.codecs(), vec![Codec::Pcma, Codec::Pcmu]);
    assert_eq!(
        sdp::choose_codec(m, &[Codec::Pcmu, Codec::Pcma]),
        Some(Codec::Pcma)
    );
    assert_eq!(sdp::choose_codec(m, &[Codec::Pcmu]), Some(Codec::Pcmu));
    assert_eq!(m.payload_type_of(Codec::Pcmu), Some(0));
    assert_eq!(m.direction(), "sendrecv");
    // only G.722 -> no codec
    let only722 = FRITZ_AUDIO_OFFER.replace("RTP/AVP 9 8 0 18 101", "RTP/AVP 9");
    let s = SessionDescription::parse(&only722).unwrap();
    assert_eq!(
        sdp::choose_codec(s.audio().unwrap(), &[Codec::Pcma, Codec::Pcmu]),
        None
    );
}

#[test]
fn audio_and_t38_offer() {
    let s = SessionDescription::parse(AUDIO_AND_T38).unwrap();
    let a = s.audio().unwrap();
    assert_eq!(s.media_addr(a), Some("10.1.1.2".parse().unwrap()));
    assert_eq!(a.codecs(), vec![Codec::Pcmu]);
    let t = s.t38().unwrap();
    assert_eq!(s.media_addr(t), Some("10.1.1.3".parse().unwrap()));
    let p = sdp::parse_t38(t);
    assert!(p.fill_bit_removal);
    assert_eq!(p.rate_management, RateManagement::LocalTcf);
    assert_eq!(p.error_correction, ErrorCorrection::None);
    assert_eq!(sdp::rejected(a).port, 0);
}

#[test]
fn generate_and_reparse() {
    let o = OriginState::new("192.0.2.7".parse().unwrap());
    let audio = sdp::audio_sdp(
        &o,
        "192.0.2.7".parse().unwrap(),
        40002,
        &[Codec::Pcma, Codec::Pcmu],
    );
    let text = String::from_utf8(sdp::render(&audio)).unwrap();
    assert!(text.starts_with("v=0\r\no=MecoFax "));
    assert!(text.contains("c=IN IP4 192.0.2.7\r\n"));
    assert!(text.contains("m=audio 40002 RTP/AVP 8 0\r\n"));
    assert!(text.contains("a=rtpmap:8 PCMA/8000\r\n"));
    assert!(text.contains("a=ptime:20\r\n"));
    let back = SessionDescription::parse(&text).unwrap();
    assert_eq!(back, audio);

    let p = T38Params {
        version: 2,
        max_bit_rate: 14400,
        error_correction: ErrorCorrection::Redundancy(3),
        ..sdp::t38_offer_params()
    };
    let t = sdp::t38_sdp(&o, "192.0.2.7".parse().unwrap(), 40004, &p);
    let text = String::from_utf8(sdp::render(&t)).unwrap();
    for line in [
        "m=image 40004 udptl t38\r\n",
        "a=T38FaxVersion:2\r\n",
        "a=T38MaxBitRate:14400\r\n",
        "a=T38FaxRateManagement:transferredTCF\r\n",
        "a=T38FaxMaxBuffer:2000\r\n",
        "a=T38FaxMaxDatagram:400\r\n",
        "a=T38FaxUdpEC:t38UDPRedundancy\r\n",
    ] {
        assert!(text.contains(line), "missing {line:?} in {text}");
    }
    let back = SessionDescription::parse(&text).unwrap();
    let p2 = sdp::parse_t38(back.t38().unwrap());
    assert_eq!(p2.version, 2);
    assert_eq!(p2.max_datagram, 400);
}

#[test]
fn malformed_sdp() {
    assert!(SessionDescription::parse("v=0\r\nthis is not sdp\r\n").is_err());
    assert!(SessionDescription::parse("v=0\r\nm=audio\r\n").is_err());
    // port 0 sections are not usable
    let s =
        SessionDescription::parse("v=0\r\nc=IN IP4 1.2.3.4\r\nm=audio 0 RTP/AVP 8\r\n").unwrap();
    assert!(s.audio().is_none());
}

#[test]
fn t38_v3_v34_negotiation_and_legacy_fallback() {
    // V.34 offerer (v3, 33600) <-> V.34 answerer (v3, 33600) -> v3, 33600
    let offer = sdp::t38_offer_params();
    assert_eq!(offer.version, 3);
    assert_eq!(offer.max_bit_rate, 33600);
    let (ans, sess) = sdp::t38_answer(&offer);
    assert_eq!(ans.version, 3);
    assert_eq!(ans.max_bit_rate, 33600);
    assert_eq!(sess.version, 3);
    assert_eq!(sess.max_bit_rate, 33600);

    // V.34 offerer (v3, 33600) <-> local cap 28800 -> v3, 28800
    let (ans, sess) = sdp::t38_answer_for(&offer, 28800);
    assert_eq!(ans.version, 3);
    assert_eq!(ans.max_bit_rate, 28800);
    assert_eq!(sess.version, 3);
    assert_eq!(sess.max_bit_rate, 28800);

    // V.34 offerer (v3, 33600) <-> FRITZ!Box answering v1/14400 -> session drops to v0/14400
    let fritz_ans = T38Params { version: 1, max_bit_rate: 14400, ..offer.clone() };
    let sess = sdp::session_params(&offer, &fritz_ans);
    assert_eq!(sess.version, 0);
    assert_eq!(sess.max_bit_rate, 14400);

    // Non-V.34 offer (max_bit_rate 14400) -> offers v0 directly
    let v17_offer = sdp::t38_offer_params_for(14400);
    assert_eq!(v17_offer.version, 0);
    assert_eq!(v17_offer.max_bit_rate, 14400);
}
