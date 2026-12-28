use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

type TestResult = Result<(), Box<dyn Error>>;

fn run(args: &[&str]) -> Result<(Option<i32>, String), Box<dyn Error>> {
    let out = Command::new(env!("CARGO_BIN_EXE_rimedelve_tools"))
        .args(args)
        .output()?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

fn scratch(name: &str, contents: &str) -> Result<String, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("rimedelve_tools_cli_{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let path: PathBuf = dir.join(name);
    std::fs::write(&path, contents)?;
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| "temp path is not utf-8".into())
}

#[test]
fn validates_the_scaffold_level() -> TestResult {
    let level = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/levels/scaffold.txt"
    );
    assert_eq!(run(&["validate-level", level])?, (Some(0), "ok\n".into()));
    Ok(())
}

#[test]
fn validates_the_scroll_test_level() -> TestResult {
    let level = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/levels/scroll-test.txt"
    );
    assert_eq!(run(&["validate-level", level])?, (Some(0), "ok\n".into()));
    Ok(())
}

#[test]
fn validates_the_grey_box_levels() -> TestResult {
    for name in ["proving.txt", "grey-box.txt"] {
        let level = format!("{}/../../assets/levels/{name}", env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            run(&["validate-level", &level])?,
            (Some(0), "ok\n".into()),
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn reports_parse_and_connectivity_errors_with_exit_1() -> TestResult {
    let ragged = scratch("ragged.txt", "####\n#@E#\n###\n")?;
    let (code, out) = run(&["validate-level", &ragged])?;
    assert_eq!(code, Some(1));
    assert!(out.contains("line 3"), "output was {out:?}");

    let walled = scratch("walled.txt", "#@#E#\n")?;
    let (code, out) = run(&["validate-level", &walled])?;
    assert_eq!(code, Some(1));
    assert!(out.contains("cannot be reached"), "output was {out:?}");

    let (code, out) = run(&["validate-level", "/nonexistent/level.txt"])?;
    assert_eq!(code, Some(1));
    assert!(out.contains("cannot read"), "output was {out:?}");
    Ok(())
}

#[test]
fn bad_usage_exits_2() -> TestResult {
    assert_eq!(run(&[])?.0, Some(2));
    assert_eq!(run(&["validate-level"])?.0, Some(2));
    Ok(())
}
