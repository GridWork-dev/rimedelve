//! Validates every WGSL file under `shaders/` with naga, with no GPU.
//!
//! naga is the shader front end wgpu 30 uses, pinned to the same version, so a file
//! that passes here is accepted by wgpu's native backends. It is not a promise about
//! the browser's own compiler, which is stricter in places and which no test here runs.
//!
//! The test discovers files by walking the directory. A shader added later is checked
//! without anyone remembering to list it.

use naga::valid::{Capabilities, ValidationFlags, Validator};
use std::fs;
use std::path::{Path, PathBuf};

/// Parses and validates `source`. `name` labels the error text. The empty capability
/// set is the WebGPU baseline: a shader that needs an optional feature fails here
/// instead of on a user's machine.
fn validate_wgsl(name: &str, source: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| {
        format!(
            "{name}: parse error\n{}",
            e.emit_to_string_with_path(source, name)
        )
    })?;
    Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map(|_| ())
        .map_err(|e| {
            format!(
                "{name}: validation error\n{}",
                e.emit_to_string_with_path(source, name)
            )
        })
}

/// Every `.wgsl` file under `dir`, any depth, sorted so failures come in a fixed order.
fn find_wgsl_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        let entries = fs::read_dir(&next).map_err(|e| format!("cannot read {next:?}: {e}"))?;
        for entry in entries {
            let path = entry
                .map_err(|e| format!("cannot read in {next:?}: {e}"))?
                .path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "wgsl") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

fn shader_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders")
}

#[test]
fn every_wgsl_file_validates() {
    let files = find_wgsl_files(&shader_dir()).expect("shader directory is readable");
    assert!(
        !files.is_empty(),
        "no .wgsl files under {:?}; the walk found nothing to validate",
        shader_dir()
    );
    let mut errors = Vec::new();
    for path in &files {
        let source = fs::read_to_string(path).expect("shader is readable UTF-8 text");
        let name = path
            .strip_prefix(shader_dir())
            .unwrap_or(path)
            .display()
            .to_string();
        if let Err(message) = validate_wgsl(&name, &source) {
            errors.push(message);
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn the_glyph_pass_is_among_the_files_found() {
    let files = find_wgsl_files(&shader_dir()).expect("shader directory is readable");
    assert!(
        files.iter().any(|f| f.ends_with("glyph_grid.wgsl")),
        "found {files:?}"
    );
}

#[test]
fn a_syntax_error_is_rejected() {
    let err = validate_wgsl("broken.wgsl", "fn main( {").expect_err("must not parse");
    assert!(err.contains("broken.wgsl: parse error"), "got {err}");
}

#[test]
fn a_parsable_but_invalid_shader_is_rejected() {
    // Integer fragment input without `@interpolate(flat)`: naga 30 does not add it by itself.
    let source = "
        struct In { @location(0) index: i32 }
        @fragment
        fn fs_main(input: In) -> @location(0) vec4<f32> {
            return vec4<f32>(f32(input.index));
        }";
    let err = validate_wgsl("noflat.wgsl", source).expect_err("must not validate");
    assert!(err.contains("noflat.wgsl: validation error"), "got {err}");
}

#[test]
fn a_valid_shader_is_accepted() {
    let source = "
        struct In { @location(0) @interpolate(flat) index: i32 }
        @fragment
        fn fs_main(input: In) -> @location(0) vec4<f32> {
            return vec4<f32>(f32(input.index));
        }";
    validate_wgsl("ok.wgsl", source).expect("valid shader");
}

#[test]
fn the_walk_finds_nested_wgsl_files_and_nothing_else() {
    let root = std::env::temp_dir().join(format!("rimedelve_wgsl_walk_{}", std::process::id()));
    let nested = root.join("a").join("b");
    fs::create_dir_all(&nested).expect("create temp dirs");
    fs::write(root.join("top.wgsl"), "").expect("write");
    fs::write(nested.join("deep.wgsl"), "").expect("write");
    fs::write(nested.join("notes.txt"), "").expect("write");
    fs::write(root.join("upper.WGSL"), "").expect("write");

    let found = find_wgsl_files(&root).expect("walk");
    fs::remove_dir_all(&root).expect("clean up");

    let names: Vec<_> = found
        .iter()
        .map(|p| p.strip_prefix(&root).expect("under root").to_path_buf())
        .collect();
    assert_eq!(
        names,
        vec![PathBuf::from("a/b/deep.wgsl"), PathBuf::from("top.wgsl")]
    );
}
