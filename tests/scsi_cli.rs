use clap::Parser;
use synesthesia::cli::Cli;

#[test]
fn process_and_replay_offer_opt_in_scsi_and_bounded_volume() {
    for mut args in [
        vec!["synesthesia", "proc"],
        vec!["synesthesia", "replay", "recording.ndjson"],
    ] {
        assert!(Cli::try_parse_from(&args).is_ok());
        args.extend(["--audio", "scsi", "--audio-volume", "18"]);
        assert!(Cli::try_parse_from(&args).is_ok());
        *args.last_mut().unwrap() = "101";
        assert!(Cli::try_parse_from(&args).is_err());
    }
}

#[test]
fn standalone_audio_requires_a_preset_and_accepts_layer_selection() {
    let parse = |flags: &[&str]| {
        Cli::try_parse_from(
            ["synesthesia", "proc"]
                .into_iter()
                .chain(flags.iter().copied()),
        )
    };
    assert!(parse(&["--audio-only"]).is_err());
    assert!(parse(&["--audio", "ambient", "--audio-only", "--snapshot"]).is_err());
    assert!(
        parse(&[
            "--audio",
            "ambient",
            "--audio-only",
            "--audio-layers",
            "disk,cpu,network"
        ])
        .is_ok()
    );
    assert!(parse(&["--audio", "ambient", "--audio-layers", "memory"]).is_err());
}
