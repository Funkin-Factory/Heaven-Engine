use crate::build_info::*;

/// `YYYYMMDD.SSSSS`: date without separators, then seconds since midnight (UTC) in
/// upper-case hex, so two builds on the same day differ.
#[test]
fn build_id_is_date_and_hex_seconds_of_day() {
    let (date, time) = BUILD_ID.split_once('.').expect("date.time");
    assert_eq!(date.len(), 8, "{BUILD_ID}");
    assert!(date.bytes().all(|b| b.is_ascii_digit()), "{BUILD_ID}");
    assert_eq!(time.len(), 5, "{BUILD_ID}");
    assert!(
        time.bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)),
        "{BUILD_ID}"
    );
    let seconds = u32::from_str_radix(time, 16).expect("hex");
    assert!(seconds < 86_400, "{BUILD_ID}");
}

#[test]
fn version_label_keeps_the_build_id_in_parentheses() {
    assert_eq!(
        version_label("0.1.0-alpha.1", "20261216.0A8C0"),
        "v0.1.0-alpha.1 (20261216.0A8C0)"
    );
    assert_eq!(
        version_label("1.0.0", "20261216.0A8C0"),
        "v1.0.0 (20261216.0A8C0)"
    );
}

#[test]
fn channel_follows_the_pre_release_part_of_the_version() {
    for (version, channel) in [
        ("0.1.0-alpha.1", ReleaseChannel::Alpha),
        ("0.2.0-dev", ReleaseChannel::Alpha),
        ("0.1.0-beta.2", ReleaseChannel::Beta),
        ("0.1.0-rc.1", ReleaseChannel::Beta),
        ("0.1.0", ReleaseChannel::Stable),
        ("1.0.0+linux-x64", ReleaseChannel::Stable),
    ] {
        assert_eq!(ReleaseChannel::from_version(version), channel, "{version}");
    }
}

#[test]
fn only_pre_release_channels_carry_a_notice() {
    let alpha = ReleaseChannel::Alpha.notice().expect("alpha notice");
    assert!(alpha.contains("alpha") && alpha.contains("subject to change"));
    let beta = ReleaseChannel::Beta.notice().expect("beta notice");
    assert!(beta.contains("beta"));
    assert_eq!(ReleaseChannel::Stable.notice(), None);
}
