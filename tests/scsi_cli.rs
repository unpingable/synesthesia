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
