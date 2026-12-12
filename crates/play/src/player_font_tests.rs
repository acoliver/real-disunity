use super::{Arguments, check_player_fonts, parse};
use std::path::PathBuf;

fn parsed(args: &[&str]) -> Result<Arguments, String> {
    parse(args.iter().map(|arg| (*arg).to_owned()))
}

#[test]
fn player_fonts_keep_exact_names_and_reject_bad_or_duplicate_entries() {
    let arguments = parsed(&[
        "--player",
        "Game_Data",
        "--player-font",
        "LegacyRuntime=/fonts/a.ttf",
        "--player-font",
        "UI Font=./font=b.ttf",
    ])
    .expect("parses");
    assert_eq!(
        arguments.player_fonts,
        [
            ("LegacyRuntime".into(), PathBuf::from("/fonts/a.ttf")),
            ("UI Font".into(), PathBuf::from("./font=b.ttf")),
        ]
    );
    for value in ["", "=font.ttf", "   =font.ttf", "Name=", "Name=  "] {
        let error = parsed(&["--player", "Game_Data", "--player-font", value])
            .err()
            .unwrap_or_else(|| panic!("`{value}` parsed"));
        assert!(
            error.starts_with(&format!("--player-font `{value}`")),
            "{error}"
        );
    }
    let error = parsed(&[
        "--player",
        "Game_Data",
        "--player-font",
        "Font=a",
        "--player-font",
        "Font=b",
    ])
    .err()
    .expect("duplicate name rejected");
    assert!(error.contains("given twice"), "{error}");
    assert_eq!(
        check_player_fonts(&parsed(&["snake", "--player-font", "Font=a"]).unwrap()).unwrap_err(),
        "--player-font applies only to --player"
    );
}
