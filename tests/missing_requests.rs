//! `require("x")` of something that is nowhere: a warning, and in the place of esbuild, Bun or Parcel an error where nothing catches it.
use std::process::Command;

fn errors(code: &str, place: Option<&str>) -> (bool, String) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("rkp-missing-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.js"), code).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rkp"));
    command.current_dir(&dir).args(["bundle", "a.js", "--outfile", "o.js", "--format", "esm", "--no-config"]).env_remove("RATHKIT_PLACE_OF");
    if let Some(place) = place {
        command.env("RATHKIT_PLACE_OF", place);
    }
    let run = command.output().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    (run.status.success(), String::from_utf8_lossy(&run.stderr).into_owned())
}

#[test]
fn what_nothing_catches_is_an_error_in_the_place_of_another_tool() {
    for code in [
        "console.log(require('nope'));",
        "export const f = () => require('nope');",
        "let f; try { f = () => require('nope'); } catch {} console.log(f);",
        "let f; try { f = 1; } catch { f = require('nope'); } console.log(f);",
        "let f; try { f = require('nope'); } catch {} console.log(f, () => require('nope'));",
        "let f; try { f = require('nope'); } finally { console.log(f); }",
        "import('nope').then(console.log);",
        "try { import('nope'); } catch {}",
    ] {
        let (built, said) = errors(code, Some("esbuild"));
        assert!(!built && said.contains("error:"), "{code}\n{said}");
        assert!(errors(code, None).0, "{code}");
    }
}

#[test]
fn what_is_caught_is_left_to_the_program() {
    for code in [
        "let f; try { f = require('nope'); } catch { f = 1; } console.log(f);",
        "export const f = () => { try { return require('nope'); } catch { return 1; } };",
        "import('nope').catch(console.log);",
        "import('nope').then(console.log, console.error);",
        "try { await import('nope'); } catch {}",
        "console.log(require.resolve('nope'));",
    ] {
        let (built, said) = errors(code, Some("esbuild"));
        assert!(built && !said.contains("nope"), "{code}\n{said}");
    }
}
