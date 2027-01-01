#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod alloc;

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[global_allocator]
static ALLOCATOR: alloc::Blocks = alloc::Blocks;

use std::process::ExitCode;
use std::time::Instant;

use rathkit_pack::lexer::{Kind, Kw, Lexer, Punct};
use rathkit_pack::parser::{ParseOptions, parse};

/// glibc's allocator grows the heap in steps of 128 KB (a system call each, and fresh pages for each step) and gives the top of
/// it back to the system whenever more than that is free. A build is short, allocates a lot and in several threads, so those calls
/// were a good part of its time. Steps of 2 MB and keeping what was taken (up to 256 MB) save them. Memory use is the same: the
/// extra is address space that is not touched, and the system takes it all back when the process ends. (Raising the threshold at
/// which big blocks get a mapping of their own was faster still, but kept more memory in use, so it is left alone.)
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_allocator() {
    unsafe extern "C" {
        fn mallopt(param: i32, value: i32) -> i32;
    }
    const M_TRIM_THRESHOLD: i32 = -1;
    const M_TOP_PAD: i32 = -2;
    // SAFETY: `mallopt` only sets allocator parameters; a value it refuses is ignored.
    unsafe {
        mallopt(M_TOP_PAD, 2 << 20);
        mallopt(M_TRIM_THRESHOLD, 256 << 20);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_allocator() {}

/// The stack the work runs on. The syntax trees are walked by recursion, and a generated file can nest a thousand levels or
/// chain a hundred thousand `+`, which the 8 MB of the process's own stack does not hold. The pages of a stack are mapped when
/// they are touched, so a big one costs address space and nothing else.
const STACK_BYTES: usize = 1 << 30;

/// The working directory. On Windows it is written out in full: the system may hand out the 8.3 short form of a folder (`RUNNER~1` for
/// `runneradmin`, in the temporary folder), while the paths of the modules are canonical, and a plugin that matches a pattern against them
/// (`createFilter` resolves its patterns from the working directory) would not match.
fn working_dir() -> std::path::PathBuf {
    let cwd = std::env::current_dir().expect("working directory");
    if cfg!(windows) {
        if let Ok(full) = std::fs::canonicalize(&cwd) {
            return rathkit_pack::resolve::without_verbatim_prefix(&full);
        }
    }
    cwd
}

fn main() -> ExitCode {
    match std::thread::Builder::new().name("rkp".to_string()).stack_size(STACK_BYTES).spawn(real_main) {
        Ok(handle) => handle.join().unwrap_or(ExitCode::FAILURE),
        // No address space for it (a low `ulimit -v`): the process's own stack, as before.
        Err(_) => real_main(),
    }
}

fn real_main() -> ExitCode {
    tune_allocator();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((cmd, _)) if cmd == "--version" || cmd == "-V" => {
            println!("rkp {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some((cmd, _)) if matches!(cmd.as_str(), "--help" | "-h" | "help") => help(rathkit_pack::help::commands()),
        Some((cmd, rest)) if rest.first().is_some_and(|a| a == "--help" || a == "-h") => match cmd.as_str() {
            "bundle" | "serve" => help(&rathkit_pack::help::options(cmd == "serve")),
            _ => help(rathkit_pack::help::commands()),
        },
        Some((cmd, files)) if cmd == "--lex-check" && !files.is_empty() => lex_check(files),
        Some((cmd, files)) if cmd == "--parse-check" && !files.is_empty() => parse_check(files),
        Some((cmd, files)) if cmd == "--minify-verify" && !files.is_empty() => minify_verify(files),
        // Development aid: prints each file as the minifier writes it.
        Some((cmd, files)) if cmd == "--minify-print" && !files.is_empty() => {
            let options = rathkit_pack::minify::Options { whitespace: true, identifiers: true, syntax: true, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
            for file in files {
                match std::fs::read_to_string(file).map_err(|e| e.to_string()).and_then(|src| rathkit_pack::minify::minify(&src, &options)) {
                    Ok(out) => println!("{out}"),
                    Err(e) => eprintln!("{file}: {e}"),
                }
            }
            ExitCode::SUCCESS
        }
        // ESTree for `this.parse` in plugins: `--estree [--script] FILE`, `-` reads standard input.
        Some((cmd, rest)) if cmd == "--estree" && !rest.is_empty() => estree_command(rest),
        // A long-lived ESTree/free-variable service for the plugin host: requests on standard input.
        Some((cmd, _)) if cmd == "--estree-server" => estree_server(),
        // Free variables of a file as a JSON array: `--globals FILE|-`.
        Some((cmd, rest)) if cmd == "--globals" && !rest.is_empty() => globals_command(&rest[0]),
        Some((cmd, files)) if cmd == "--parse-verdicts" && !files.is_empty() => parse_verdicts(files, false),
        Some((cmd, files)) if cmd == "--script-verdicts" && !files.is_empty() => parse_verdicts(files, true),
        Some((cmd, files)) if cmd == "--scopes" && files.len() == 1 => dump_scopes(&files[0]),
        Some((cmd, files)) if cmd == "--bench" && !files.is_empty() => bench(files),
        Some((cmd, rest)) if cmd == "bundle" && !rest.is_empty() => bundle_command(rest, false),
        // The development server: the build in memory, reloads on change.
        Some((cmd, rest)) if cmd == "serve" => bundle_command(rest, true),
        // The optional checker, a separate program found the way cargo finds `cargo-*` (src/checker.rs); nothing of it is in rkp.
        Some((cmd, rest)) if cmd == "check" => check_command(rest),
        // A page for reading a metafile: `rkp analyze META.json [--outfile REPORT.html]` (src/analyze.rs).
        Some((cmd, rest)) if cmd == "analyze" => analyze_command(rest),
        // Which tool a project builds with, and the equivalent commands: `rkp migrate [DIR] [--write]` (src/migrate.rs).
        Some((cmd, rest)) if cmd == "migrate" => migrate_command(rest),
        // A framework's own command, with the builds it asks Vite for done here: `rkp exec astro build` (src/plugins/exec.mjs).
        Some((cmd, rest)) if cmd == "exec" && !rest.is_empty() => match rathkit_pack::plugins::exec(&rest[0], &rest[1..], || {
            catch_interrupt();
            &INTERRUPTED
        }) {
            Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
            Err(message) => {
                eprintln!("error: rkp exec: {message}");
                ExitCode::FAILURE
            }
        },
        // For `rkp(options)` of the npm package.
        Some((cmd, [part])) if cmd == "--plugin-host" && rathkit_pack::plugins::functions_source(part).is_some() => help(rathkit_pack::plugins::functions_source(part).unwrap_or_default()),
        Some((cmd, [])) if cmd == "--plugin-host" => help(rathkit_pack::plugins::host_source()),
        // For Vitest under `rkp exec` (src/plugins/exec.mjs): the modules that its tests need, made ready for Vite's module runner.
        Some((cmd, [])) if cmd == "--runner-modules" => {
            let mut request = String::new();
            match std::io::Read::read_to_string(&mut std::io::stdin(), &mut request).map_err(|e| e.to_string()).and_then(|_| rathkit_pack::bundle::answer_runner(&request)) {
                Ok(answer) => help(&answer),
                Err(message) => {
                    eprintln!("error: --runner-modules: {message}");
                    ExitCode::FAILURE
                }
            }
        }
        Some((cmd, files)) if cmd == "--graph" && !files.is_empty() => graph(files),
        Some((cmd, files)) if cmd == "--resolve-dump" && !files.is_empty() => resolve_dump(files),
        Some((cmd, files)) if cmd == "--ts-verdicts" && !files.is_empty() => ts_verdicts(files),
        Some((cmd, files)) if cmd == "--link-dump" && !files.is_empty() => link_dump(files),
        _ => {
            eprintln!("{}\nDevelopment aids:\n  rkp --lex-check|--parse-check|--parse-verdicts|--script-verdicts|--bench <file.js>...\n  rkp --scopes <file.js>\n  rkp --graph <entry.js>... [--quiet] [--threads N] [--external NAME]... [--condition NAME]...", rathkit_pack::help::commands());
            ExitCode::from(2)
        }
    }
}

/// Help that was asked for is what the program prints, and no failure. (`rkp bundle --help | head` closes the output early.)
fn help(text: &str) -> ExitCode {
    let _ = std::io::Write::write_all(&mut std::io::stdout(), text.as_bytes());
    ExitCode::SUCCESS
}

/// `rkp migrate [DIR] [--write] [--no-run]`: the tools of a project (esbuild, Vite, webpack, Rollup) and the `rkp` commands that replace them; `--write`
/// adds them to the scripts of package.json under new names.
fn migrate_command(args: &[String]) -> ExitCode {
    let (mut dir, mut write, mut run_config) = (None, false, true);
    for arg in args {
        match arg.as_str() {
            "--write" => write = true,
            "--no-run" => run_config = false,
            a if a.starts_with("--") => {
                eprintln!("error: rkp migrate: unknown option {a}");
                return ExitCode::from(2);
            }
            _ if dir.is_none() => dir = Some(arg.clone()),
            _ => {
                eprintln!("error: rkp migrate takes one folder");
                return ExitCode::from(2);
            }
        }
    }
    let dir = std::path::PathBuf::from(dir.unwrap_or_else(|| ".".to_string()));
    if !dir.is_dir() {
        eprintln!("error: {}: not a folder", dir.display());
        return ExitCode::from(2);
    }
    let found = rathkit_pack::migrate::detect_with(&dir, run_config);
    print!("{}", rathkit_pack::migrate::report(&dir, &found));
    if found.is_empty() {
        return ExitCode::from(1);
    }
    if write {
        match rathkit_pack::migrate::write(&dir, &found) {
            Ok(log) => log.iter().for_each(|line| println!("{line}")),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(1);
            }
        }
    }
    ExitCode::SUCCESS
}

/// `rkp analyze META.json [--outfile REPORT.html]`: the HTML report of a metafile, on the standard output unless a file is named.
fn analyze_command(args: &[String]) -> ExitCode {
    let (mut input, mut outfile) = (None, None);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--outfile" => outfile = it.next().cloned(),
            a if a.starts_with("--outfile=") => outfile = Some(a["--outfile=".len()..].to_string()),
            a if a.starts_with("--") => {
                eprintln!("error: rkp analyze: unknown option {a}");
                return ExitCode::from(2);
            }
            _ if input.is_none() => input = Some(arg.clone()),
            _ => {
                eprintln!("error: rkp analyze takes one metafile");
                return ExitCode::from(2);
            }
        }
    }
    let Some(input) = input else {
        eprintln!("usage: rkp analyze META.json [--outfile REPORT.html]   (META.json is made by rkp bundle --metafile=META.json)");
        return ExitCode::from(2);
    };
    let text = match std::fs::read_to_string(&input) {
        Ok(text) => text,
        Err(e) => {
            eprintln!("error: {input}: {e}");
            return ExitCode::from(2);
        }
    };
    let page = match rathkit_pack::analyze::report(&text) {
        Ok(page) => page,
        Err(e) => {
            eprintln!("error: {input}: {e}");
            return ExitCode::from(1);
        }
    };
    match outfile {
        Some(file) => match std::fs::write(&file, page) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {file}: {e}");
                ExitCode::from(1)
            }
        },
        None => {
            use std::io::Write;
            let _ = std::io::stdout().write_all(page.as_bytes());
            ExitCode::SUCCESS
        }
    }
}

/// `rkp check ARGS...`: runs the optional checker with the same arguments and its exit code.
fn check_command(args: &[String]) -> ExitCode {
    let (found, _) = rathkit_pack::checker::find();
    let Some(checker) = found else {
        eprintln!("{}", rathkit_pack::checker::not_installed_message());
        return ExitCode::from(2);
    };
    match std::process::Command::new(&checker).args(args).status() {
        Ok(status) => ExitCode::from(status.code().map_or(1, |c| c as u8)),
        Err(e) => {
            eprintln!("rkp check: cannot run {}: {e}", checker.display());
            ExitCode::from(2)
        }
    }
}

/// Development aid: minifies each file as a module (those that parse as one) and checks the
/// result is the same program under other names. Files that need script mode are skipped.
fn minify_verify(files: &[String]) -> ExitCode {
    let options = rathkit_pack::minify::Options { whitespace: true, identifiers: true, syntax: true, keep_top_level: false, keep_names: None, legacy: false, strict: false, sloppy: false, old_assign: false, old_null: false, reserved: &[], top_level: false };
    let (mut checked, mut skipped, mut failures, mut before, mut after) = (0, 0, 0, 0usize, 0usize);
    for file in files {
        let Ok(src) = std::fs::read_to_string(file) else { continue };
        if parse(&src, ParseOptions::new(true)).is_err() {
            skipped += 1;
            continue;
        }
        match rathkit_pack::minify::verify(&src, &options) {
            Ok(()) => {
                checked += 1;
                before += src.len();
                after += rathkit_pack::minify::minify(&src, &options).map_or(0, |m| m.len());
            }
            Err(problem) => {
                failures += 1;
                if failures <= 10 {
                    println!("FAIL {file}: {problem}");
                }
            }
        }
    }
    println!("{checked} files verified, {failures} failures, {skipped} skipped (not modules); {before} bytes became {after}");
    if failures == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Development aid: lexes files the way a parser would drive the lexer, without building a
/// tree. Regex-versus-division is guessed from the previous token, which is wrong in a few
/// rare spots (`) /re/` after an `if (...)`), so a reported error here may be this guess
/// and not the lexer.
fn lex_check(files: &[String]) -> ExitCode {
    let (mut bytes, mut tokens, mut failures) = (0usize, 0usize, 0usize);
    let started = Instant::now();
    for file in files {
        let src = match std::fs::read_to_string(file) {
            Ok(src) => src,
            Err(e) => {
                eprintln!("{file}: {e}");
                failures += 1;
                continue;
            }
        };
        bytes += src.len();
        match lex_all(&src) {
            Ok(n) => tokens += n,
            Err(e) => {
                let line = src[..(e.pos as usize).min(src.len())].matches('\n').count() + 1;
                eprintln!("{file}:{line}: {e}");
                failures += 1;
            }
        }
    }
    let secs = started.elapsed().as_secs_f64();
    println!(
        "{} files, {} MB, {} tokens, {} failed, {:.1} ms ({:.0} MB/s)",
        files.len(),
        bytes / 1_000_000,
        tokens,
        failures,
        secs * 1000.0,
        bytes as f64 / 1e6 / secs.max(1e-9)
    );
    if failures == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn lex_all(src: &str) -> Result<usize, rathkit_pack::lexer::LexError> {
    let mut lexer = Lexer::new(src)?;
    // Open `{` count for each template substitution we are inside.
    let mut template_braces: Vec<u32> = Vec::new();
    let mut prev: Option<Kind> = None;
    let mut count = 0;
    loop {
        let mut tok = lexer.next_token()?;
        match tok.kind {
            Kind::Eof => return Ok(count),
            Kind::Punct(Punct::Slash | Punct::SlashEq) if regex_allowed(prev) => tok = lexer.rescan_regex(tok)?,
            Kind::Punct(Punct::Gt) => tok = lexer.rescan_gt(tok),
            Kind::TemplateHead => template_braces.push(0),
            Kind::Punct(Punct::LBrace) => {
                if let Some(open) = template_braces.last_mut() {
                    *open += 1;
                }
            }
            Kind::Punct(Punct::RBrace) => match template_braces.last_mut() {
                Some(0) => {
                    tok = lexer.rescan_template_continuation(tok)?;
                    if tok.kind == Kind::TemplateTail {
                        template_braces.pop();
                    }
                }
                Some(open) => *open -= 1,
                None => {}
            },
            _ => {}
        }
        prev = Some(tok.kind);
        count += 1;
    }
}

fn regex_allowed(prev: Option<Kind>) -> bool {
    match prev {
        None => true,
        Some(Kind::Punct(p)) => !matches!(p, Punct::RParen | Punct::RBracket | Punct::RBrace | Punct::PlusPlus | Punct::MinusMinus),
        Some(Kind::Keyword(k)) => !matches!(k, Kw::This | Kw::Super | Kw::Null | Kw::True | Kw::False),
        Some(Kind::TemplateHead | Kind::TemplateMiddle) => true,
        Some(_) => false,
    }
}

/// Development aid: parses each file as a module, falling back to a script (CommonJS files
/// are not valid modules), and reports files that fail both ways.
fn parse_check(files: &[String]) -> ExitCode {
    let (mut bytes, mut nodes, mut modules, mut scripts, mut failures) = (0usize, 0usize, 0, 0, 0);
    let started = Instant::now();
    for file in files {
        let src = match std::fs::read_to_string(file) {
            Ok(src) => src,
            Err(e) => {
                eprintln!("{file}: {e}");
                failures += 1;
                continue;
            }
        };
        bytes += src.len();
        match parse(&src, ParseOptions::new(true)) {
            Ok(parsed) => {
                if let Err(problem) = parsed.ast.check_invariants() {
                    eprintln!("{file}: broken tree: {problem}");
                    failures += 1;
                }
                nodes += parsed.ast.node_count();
                modules += 1;
            }
            Err(module_error) => match parse(&src, ParseOptions::new(false)) {
                Ok(parsed) => {
                    if let Err(problem) = parsed.ast.check_invariants() {
                        eprintln!("{file}: broken tree: {problem}");
                        failures += 1;
                    }
                    nodes += parsed.ast.node_count();
                    scripts += 1;
                }
                Err(script_error) => {
                    // Report the script error: it is the more likely to be a real bug, since
                    // a module-only construct would have parsed in the module attempt.
                    let error = if src.contains("import ") || src.contains("export ") { module_error } else { script_error };
                    let line = src[..(error.pos as usize).min(src.len())].matches('\n').count() + 1;
                    eprintln!("{file}:{line}: {error}");
                    failures += 1;
                }
            },
        }
    }
    let secs = started.elapsed().as_secs_f64();
    println!(
        "{} files ({} module, {} script), {} MB, {} nodes, {} failed, {:.1} ms ({:.0} MB/s)",
        files.len(),
        modules,
        scripts,
        bytes / 1_000_000,
        nodes,
        failures,
        secs * 1000.0,
        bytes as f64 / 1e6 / secs.max(1e-9)
    );
    if failures == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Development aid: prints `path<TAB>module|script|fail` per file, for comparing against
/// another engine (see tools/diff-v8.mjs). With `script_only`, modules are not tried, which
/// exercises sloppy-mode behavior that a valid module would otherwise hide.
fn parse_verdicts(files: &[String], script_only: bool) -> ExitCode {
    for file in files {
        let Ok(src) = std::fs::read_to_string(file) else { continue };
        let verdict = if !script_only && accepts(&src, true) {
            "module"
        } else if accepts(&src, false) {
            "script"
        } else {
            "fail"
        };
        println!("{file}\t{verdict}");
    }
    ExitCode::SUCCESS
}

/// Whether a bundler would accept `src`: it parses, and its scopes are consistent.
fn accepts(src: &str, module: bool) -> bool {
    parse(src, ParseOptions::new(module)).is_ok()
}

/// Development aid: prints the scope tree with each scope's symbols.
fn dump_scopes(file: &str) -> ExitCode {
    let src = match std::fs::read_to_string(file) {
        Ok(src) => src,
        Err(e) => {
            eprintln!("{file}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let parsed = match parse(&src, ParseOptions::new(true)) {
        Ok(parsed) => parsed,
        Err(_) => match parse(&src, ParseOptions::new(false)) {
            Ok(parsed) => parsed,
            Err(e) => {
                eprintln!("{file}: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    let (ast, sem) = (&parsed.ast, &parsed.semantic);
    for (id, scope) in sem.scopes() {
        let mut depth = 0;
        let mut up = scope.parent;
        while let Some(p) = up {
            depth += 1;
            up = sem.scope(p).parent;
        }
        let eval = if scope.flags & rathkit_pack::semantic::scope_flags::HAS_EVAL != 0 { " [eval]" } else { "" };
        println!("{}{:?} #{}{}", "  ".repeat(depth), scope.kind, id.index(), eval);
        for &sym in scope.symbols() {
            let s = sem.symbol(sym);
            let mut notes = String::new();
            if s.flags & rathkit_pack::semantic::symbol_flags::EXPORTED != 0 {
                notes.push_str(" exported");
            }
            if s.flags & rathkit_pack::semantic::symbol_flags::DYNAMIC != 0 {
                notes.push_str(" dynamic");
            }
            println!("{}  {} {:?} reads={} writes={}{}", "  ".repeat(depth), ast.atom(s.name), s.kind, s.reads, s.writes, notes);
        }
    }
    let globals: Vec<String> = sem
        .unresolved()
        .iter()
        .filter_map(|&n| match ast[n].kind {
            rathkit_pack::ast::NodeKind::Ident(a) => Some(ast.atom(a).to_string()),
            _ => None,
        })
        .collect();
    let mut unique = globals.clone();
    unique.sort();
    unique.dedup();
    println!("globals: {}", unique.join(", "));
    ExitCode::SUCCESS
}

/// Development aid: times lexing and parsing (which includes scope analysis) over many files,
/// read once up front.
fn bench(files: &[String]) -> ExitCode {
    let sources: Vec<String> = files.iter().filter_map(|f| std::fs::read_to_string(f).ok()).collect();
    let bytes: usize = sources.iter().map(|s| s.len()).sum();
    let mb = bytes as f64 / 1e6;
    let (mut lex_s, mut parse_s) = (0.0, 0.0);
    let (mut parsed, mut nodes, mut scopes, mut symbols) = (0, 0usize, 0usize, 0usize);
    let mut per_file: Vec<(f64, usize, usize)> = Vec::new();
    for (i, src) in sources.iter().enumerate() {
        let t = Instant::now();
        let _ = lex_all(src);
        lex_s += t.elapsed().as_secs_f64();
        let t = Instant::now();
        let Ok(result) = parse(src, ParseOptions::new(true)) else { continue };
        let took = t.elapsed().as_secs_f64();
        parse_s += took;
        if src.len() > 200_000 {
            per_file.push((took * 1e3 / (src.len() as f64 / 1e6), src.len(), i));
        }
        parsed += 1;
        nodes += result.ast.node_count();
        scopes += result.semantic.scopes().count();
        symbols += result.semantic.symbols().count();
    }
    println!("{} files, {:.1} MB; parsed {} as modules; {} nodes, {} scopes, {} symbols", sources.len(), mb, parsed, nodes, scopes, symbols);
    println!("  lex-only (heuristic regex):   {:6.1} ms  {:5.0} MB/s", lex_s * 1e3, mb / lex_s);
    println!("  parse + scope analysis:       {:6.1} ms  {:5.0} MB/s", parse_s * 1e3, mb / parse_s);
    per_file.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("  slowest large files to parse (ms per MB):");
    for (ms_per_mb, len, i) in per_file.iter().take(4) {
        println!("    {:7.1} ms/MB  {:6.1} MB  {}", ms_per_mb, *len as f64 / 1e6, files.get(*i).map_or("", |f| f.as_str()).rsplit('/').next().unwrap_or(""));
    }
    if let Some(median) = per_file.get(per_file.len() / 2) {
        println!("  median over {} large files: {:.1} ms/MB", per_file.len(), median.0);
    }
    ExitCode::SUCCESS
}

/// Development aid: builds the module graph from the given entries and prints it.
fn graph(args: &[String]) -> ExitCode {
    use rathkit_pack::graph::{Edge, GraphOptions, Severity, build};
    let mut entries = Vec::new();
    let mut options = GraphOptions::default();
    let mut quiet = false;
    let mut shake_report = false;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--quiet" => quiet = true,
            "--shake" => shake_report = true,
            "--threads" => options.threads = it.next().and_then(|n| n.parse().ok()).unwrap_or(0),
            "--external" => options.external.extend(it.next().cloned()),
            "--condition" => options.resolve.conditions.extend(it.next().cloned()),
            _ => entries.push(arg.clone()),
        }
    }
    let cwd = std::env::current_dir().expect("working directory");
    let started = Instant::now();
    let graph = build(&cwd, &entries, &options);
    let elapsed = started.elapsed();
    let show = |path: &std::path::Path| path.strip_prefix(&cwd).unwrap_or(path).display().to_string();
    if !quiet {
        for module in &graph.modules {
            println!("{:>5} {:?} {}", module.id.index(), module.kind, show(&module.path));
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                let target = match edge {
                    Edge::Module(id) => format!("-> {}", show(&graph.module(*id).path)),
                    Edge::External(name) => format!("-> external {name}"),
                    Edge::Unresolved => "-> UNRESOLVED".to_string(),
                    Edge::Unasked => "-> not read: nothing asks for it".to_string(),
                };
                println!("        {:?} {} {target}", request.kind, request.specifier);
            }
        }
    }
    let (mut errors, mut warnings) = (0, 0);
    for d in &graph.diagnostics {
        match d.severity {
            Severity::Error => errors += 1,
            Severity::Warning => warnings += 1,
        }
        let label = if d.severity == Severity::Error { "error" } else { "warning" };
        let place = match (&d.file, d.pos) {
            (Some(file), Some(pos)) => {
                let text = std::fs::read_to_string(file).unwrap_or_default();
                let before = &text.as_bytes()[..(pos as usize).min(text.len())];
                let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
                let col = before.iter().rev().take_while(|&&b| b != b'\n').count() + 1;
                format!("{}:{line}:{col}: ", show(file))
            }
            (Some(file), None) => format!("{}: ", show(file)),
            _ => String::new(),
        };
        eprintln!("{place}{label}: {}", d.message);
    }
    if !quiet || errors == 0 {
        let linked = rathkit_pack::link::link(&graph);
        let started = Instant::now();
        let _ = started;
        for d in &linked.diagnostics {
            let file = d.file.as_deref().map(&show).unwrap_or_default();
            eprintln!("{file}: error: {}", d.message);
            errors += 1;
        }
        let bound: usize = linked.links.imports.iter().map(|m| m.len()).sum();
        println!("linked {bound} import bindings, {} link errors", linked.diagnostics.len());
    }
    if shake_report {
        let linked = rathkit_pack::link::link(&graph);
        let started = Instant::now();
        let shaken = rathkit_pack::shake::shake(&graph, &linked);
        let took = started.elapsed();
        let (live, total) = shaken.part_counts();
        let kept_bytes: usize = graph
            .modules
            .iter()
            .zip(&shaken.modules)
            .map(|(module, shake)| match (&module.parsed, module.kind) {
                (Some(parsed), rathkit_pack::graph::ModuleKind::Esm) => {
                    shake.parts.iter().zip(&shake.live).filter(|(_, l)| **l).map(|(p, _)| (parsed.ast[p.stmt].span.end - parsed.ast[p.stmt].span.start) as usize).sum::<usize>()
                }
                _ if shake.included => module.source.len(),
                _ => 0,
            })
            .sum();
        let total_bytes: usize = graph.modules.iter().map(|m| m.source.len()).sum();
        println!(
            "shaken: {}/{} modules, {live}/{total} statements, {:.1} of {:.1} MB kept ({:.0}%), {:.0} ms",
            shaken.included_modules(),
            graph.modules.len(),
            kept_bytes as f64 / 1e6,
            total_bytes as f64 / 1e6,
            100.0 * kept_bytes as f64 / total_bytes.max(1) as f64,
            took.as_secs_f64() * 1e3
        );
    }
    let bytes: usize = graph.modules.iter().map(|m| m.source.len()).sum();
    println!(
        "{} modules, {:.1} MB, {errors} errors, {warnings} warnings, {:.0} ms ({:.0} MB/s)",
        graph.modules.len(),
        bytes as f64 / 1e6,
        elapsed.as_secs_f64() * 1e3,
        bytes as f64 / 1e6 / elapsed.as_secs_f64()
    );
    if errors > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// Development aid: prints `file<TAB>specifier<TAB>resolved` for every request in the given
/// files, resolved the way Node's `require` does, for comparing against Node itself.
fn resolve_dump(files: &[String]) -> ExitCode {
    use rathkit_pack::module::ModuleRecord;
    use rathkit_pack::resolve::{ResolveKind, ResolveOptions, Resolver};
    let options = ResolveOptions {
        extensions: [".js", ".json", ".node"].map(String::from).to_vec(),
        main_fields: vec!["main".to_string()],
        conditions: ["node", "module-sync"].map(String::from).to_vec(),
        ..ResolveOptions::default()
    };
    let resolver = Resolver::new(options);
    let kind = if std::env::var_os("RESOLVE_KIND").is_some_and(|k| k == "import") { ResolveKind::Import } else { ResolveKind::Require };
    for file in files {
        let Ok(src) = std::fs::read_to_string(file) else { continue };
        let parsed = parse(&src, ParseOptions::new(false)).or_else(|_| parse(&src, ParseOptions::new(true)));
        let Ok(parsed) = parsed else { continue };
        let record = ModuleRecord::build(&parsed);
        let dir = std::path::Path::new(file).parent().unwrap();
        for request in &record.requests {
            if rathkit_pack::graph::is_node_builtin(&request.specifier) {
                continue;
            }
            let result = match resolver.resolve(dir, &request.specifier, kind) {
                Ok(found) => found.path.display().to_string(),
                Err(e) => format!("ERROR {e}"),
            };
            println!("{file}\t{}\t{result}", request.specifier);
        }
    }
    ExitCode::SUCCESS
}

/// Development aid: for each entry whose whole import closure is plain ES modules, prints the
/// closure's edges and the entry's namespace names, for comparing against Node's own linker
/// (`tools/diff-link.mjs`). Entries that reach CommonJS, JSON, externals or errors are skipped.
fn link_dump(entries: &[String]) -> ExitCode {
    use rathkit_pack::graph::{Edge, GraphOptions, ModuleKind, build};
    use rathkit_pack::link::{export_names, link};
    let cwd = std::env::current_dir().expect("working directory");
    let options = GraphOptions { threads: 1, node_builtins: true, ..GraphOptions::default() };
    for entry in entries {
        let graph = build(&cwd, std::slice::from_ref(entry), &options);
        let pure = !graph.has_errors()
            && graph.diagnostics.is_empty()
            && graph.modules.iter().all(|m| m.kind == ModuleKind::Esm && m.edges.iter().all(|e| matches!(e, Edge::Module(_))));
        if !pure || graph.entries.is_empty() {
            continue;
        }
        let linked = link(&graph);
        let root = graph.entries[0];
        println!("ENTRY\t{}", graph.module(root).path.display());
        for module in &graph.modules {
            for (request, edge) in module.record.requests.iter().zip(&module.edges) {
                if let Edge::Module(id) = edge {
                    println!("EDGE\t{}\t{}\t{}", module.path.display(), request.specifier, graph.module(*id).path.display());
                }
            }
        }
        println!("NAMES\t{}", export_names(&graph, root).join("\u{1f}"));
        println!("ERRORS\t{}", linked.diagnostics.len());
    }
    ExitCode::SUCCESS
}

/// `rkp bundle ENTRY... [--outfile FILE]`: builds one ES module file from the entries.
fn bundle_command(args: &[String], serve: bool) -> ExitCode {
    // esbuild's spellings (`--outfile=FILE`, `--external:NAME`, ...) are rewritten into the ones below (src/cli_compat.rs).
    let args = &match rathkit_pack::cli_compat::esbuild_spellings(args) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    loop {
        match bundle_once(args, serve) {
            Done::Exit(code) => return code,
            Done::Restart => continue,
        }
    }
}

fn bundle_once(args: &[String], serve: bool) -> Done {
    use rathkit_pack::graph::GraphOptions;
    let mut entries = Vec::new();
    let mut options = GraphOptions::default();
    // In the place of esbuild, JSX that nothing is said about calls `React.createElement`.
    if std::env::var_os("RATHKIT_PLACE_OF").is_some_and(|tool| tool == "esbuild") {
        options.jsx.automatic = false;
    }
    // (From `rkp('bun', { features })`.)
    options.dropped.features = std::env::var("RATHKIT_FEATURES").ok().map(|all| all.split(',').map(str::to_string).collect());
    let mut outfile: Option<String> = None;
    let mut treeshake = true;
    let mut allow_overwrite = false;
    let mut hmr = false;
    let mut react_refresh: Option<bool> = None;
    let mut https = false;
    let mut https_cert: Option<String> = None;
    let mut https_key: Option<String> = None;
    let mut main_fields_set = false;
    let mut tsconfig_path: Option<String> = None;
    let mut outdir: Option<String> = None;
    let mut use_tsconfig = true;
    let mut config_path: Option<String> = None;
    let mut use_config = true;
    let mut watch = serve;
    // (`None`: not said on the command line, so a config may say it.)
    let mut port: Option<u16> = None;
    let mut host_name: Option<String> = None;
    let mut open_page: Option<String> = None;
    let mut mode = String::new();
    let mut ssr = false;
    let mut app = false;
    let mut environment: Option<String> = None;
    let mut cli_defines: Vec<rathkit_pack::define::Define> = Vec::new();
    // Values of the environment that another tool writes into the program. They may be secret, and every user of a computer can read a command line.
    if let Some(given) = std::env::var("RATHKIT_DEFINES").ok().filter(|text| !text.is_empty()) {
        let values = rathkit_pack::json::Json::parse(&given).ok();
        for (key, value) in values.iter().flat_map(|v| v.as_object().unwrap_or_default()) {
            if let rathkit_pack::json::Json::String(text) = value {
                match rathkit_pack::define::Define::parse(key, text) {
                    Ok(define) => {
                        cli_defines.push(define.clone());
                        options.defines.add(define);
                    }
                    Err(message) => {
                        eprintln!("error: {message}");
                        return Done::Exit(ExitCode::from(2));
                    }
                }
            }
        }
    }
    let mut federation_file: Option<String> = None;
    let mut cors_origins: Vec<String> = Vec::new();
    let mut real_federation_plugin = false;
    // `import.meta.env`: where the .env files are, which names reach the program, and whether the files are read at all.
    let mut env_dir: Option<String> = None;
    let mut env_prefixes: Vec<String> = Vec::new();
    let mut env_files = true;
    let mut public_path_given = false;
    let mut chunk_global: Option<String> = None;
    let mut metafile: Option<String> = None;
    let mut list_files: Option<String> = None;
    let mut dts = false;
    let mut formats = vec![rathkit_pack::bundle::Format::Esm];
    let mut format_given = false;
    let mut exports_given = false;
    let mut preserve_root: Option<String> = None;
    let mut write_exports: Option<String> = None;
    let mut ready_file: Option<String> = None;
    let mut depfile: Option<String> = None;
    let mut dts_dir: Option<String> = None;
    let mut dts_bundle = false;
    let mut inject_files: Vec<String> = Vec::new();
    let mut tsconfig_raw: Option<String> = None;
    let mut target_given = false;
    let mut supported: Vec<(String, bool)> = Vec::new();
    let mut kept_names: Vec<String> = Vec::new();
    let mut browserslist_queries: Option<String> = None;
    let mut bundle_options = rathkit_pack::bundle::Options::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--outfile" => outfile = it.next().cloned(),
            "--no-treeshake" => treeshake = false,
            "--allow-overwrite" => allow_overwrite = true,
            // --hmr (serve): modules are replaced in the running page instead of reloading it.
            "--hmr" => hmr = true,
            // --react-refresh / --no-react-refresh (with --hmr): components keep their state; by default on when the project has react-refresh.
            "--react-refresh" => react_refresh = Some(true),
            "--no-react-refresh" => react_refresh = Some(false),
            // --https [--https-cert FILE --https-key FILE] (serve): TLS in front of the dev server.
            "--https" => https = true,
            "--https-cert" => {
                https = true;
                https_cert = it.next().cloned();
            }
            "--https-key" => {
                https = true;
                https_key = it.next().cloned();
            }
            "--original-paths" => bundle_options.original_paths = true,
            "--external" => options.external.extend(it.next().cloned()),
            "--condition" => options.resolve.conditions.extend(it.next().cloned()),
            "--platform-browser" => options.node_builtins = false,
            "--config" => config_path = it.next().cloned(),
            "--no-config" => use_config = false,
            "--watch" => watch = true,
            "--port" => port = Some(it.next().and_then(|p| p.parse().ok()).unwrap_or(5173)),
            // --port=N, like the other flags with a value; 0 asks the system for a free port, and the line that says where the server listens names it.
            arg if arg.starts_with("--port=") => port = Some(arg["--port=".len()..].parse().unwrap_or(5173)),
            // --ready-file=FILE: written once the first build is done and the server is listening or the files are watched (see `write_ready`).
            arg if arg == "--ready-file" || arg.starts_with("--ready-file=") => {
                ready_file = if arg == "--ready-file" { it.next().cloned() } else { Some(arg["--ready-file=".len()..].to_string()) };
            }
            "--host" => host_name = Some(it.next().cloned().unwrap_or_else(|| "localhost".into())),
            // --open, --open=/page (serve): the page is opened in a browser when the server is up.
            "--open" => open_page = Some(String::new()),
            arg if arg.starts_with("--open=") => open_page = Some(arg["--open=".len()..].to_string()),
            // --ssr: the program is for a server. --environment NAME: the environment of a Vite config to build.
            "--ssr" => ssr = true,
            "--environment" => environment = it.next().cloned(),
            // --app: every environment of a Vite config, as its plugins have them built.
            "--app" => app = true,
            "--mode" => mode = it.next().cloned().unwrap_or_default(),
            "--tsconfig" => tsconfig_path = it.next().cloned(),
            "--no-tsconfig" => use_tsconfig = false,
            "--splitting" => bundle_options.splitting = true,
            "--chunk-global" => chunk_global = it.next().cloned(),
            arg if arg.starts_with("--chunk-global=") => chunk_global = Some(arg["--chunk-global=".len()..].to_string()),
            "--federation" => federation_file = it.next().cloned(),
            "--cors-origin" => cors_origins.extend(it.next().cloned()),
            "--real-federation-plugin" => real_federation_plugin = true,
            "--minify" => {
                bundle_options.minify.whitespace = true;
                bundle_options.minify.identifiers = true;
                bundle_options.minify.syntax = true;
            }
            "--minify-syntax" => bundle_options.minify.syntax = true,
            "--minify-whitespace" => bundle_options.minify.whitespace = true,
            "--minify-identifiers" => bundle_options.minify.identifiers = true,
            "--keep-names" => bundle_options.minify.keep_names = Some(true),
            "--no-keep-names" => bundle_options.minify.keep_names = Some(false),
            // --keep-name NAME: a name that is not shortened, and that nothing else is given.
            "--keep-name" => kept_names.extend(it.next().cloned()),
            // --top-level: what a script declares at its top is for that script alone.
            "--top-level" => bundle_options.minify.top_level = true,
            "--charset" => match it.next().map(String::as_str) {
                Some("ascii") => bundle_options.escape.non_ascii = true,
                Some("utf8") => bundle_options.escape.non_ascii = false,
                other => {
                    eprintln!("error: --charset is utf8 or ascii, not '{}'", other.unwrap_or_default());
                    return Done::Exit(ExitCode::from(2));
                }
            },
            "--inline-script" => bundle_options.escape.end_of_script = true,
            "--all-comments" => bundle_options.all_comments = true,
            // --minify-target LIST: syntax that the minifier may write, where the sources are not to be rewritten for it.
            "--minify-target" => match rathkit_pack::target::Target::parse(it.next().map_or("", String::as_str)) {
                Ok(target) => bundle_options.minify_target = Some(target),
                Err(message) => {
                    eprintln!("error: {message}");
                    return Done::Exit(ExitCode::from(2));
                }
            },
            "--outdir" => outdir = it.next().cloned(),
            "--sourcemap" | "--sourcemap=linked" => bundle_options.sourcemap = rathkit_pack::bundle::SourceMapMode::Linked,
            "--sourcemap=inline" => bundle_options.sourcemap = rathkit_pack::bundle::SourceMapMode::Inline,
            "--sourcemap=external" => bundle_options.sourcemap = rathkit_pack::bundle::SourceMapMode::External,
            "--no-sources-content" => bundle_options.sources_content = false,
            // --format esm|cjs|iife, or a list for a library: --format esm,cjs writes each (.mjs and .cjs).
            arg if arg == "--format" || arg.starts_with("--format=") => {
                let value = if arg == "--format" { it.next().cloned().unwrap_or_default() } else { arg["--format=".len()..].to_string() };
                formats.clear();
                format_given = true;
                bundle_options.universal = None;
                let listed = value.contains(',');
                for name in value.split(',') {
                    let format = match name {
                        "cjs" => rathkit_pack::bundle::Format::Cjs,
                        "umd" | "amd" => {
                            bundle_options.universal = Some(if name == "umd" { rathkit_pack::bundle::Universal::Umd } else { rathkit_pack::bundle::Universal::Amd });
                            rathkit_pack::bundle::Format::Cjs
                        }
                        "iife" => rathkit_pack::bundle::Format::Iife,
                        "esm" | "es" => rathkit_pack::bundle::Format::Esm,
                        _ => {
                            eprintln!("error: --format is esm, cjs, iife, umd or amd (or a list of esm and cjs), not '{name}'");
                            return Done::Exit(ExitCode::from(2));
                        }
                    };
                    if !formats.contains(&format) {
                        formats.push(format);
                    }
                }
                if listed && (formats.contains(&rathkit_pack::bundle::Format::Iife) || bundle_options.universal.is_some()) {
                    eprintln!("error: --format iife, umd and amd cannot be listed with another format");
                    return Done::Exit(ExitCode::from(2));
                }
                bundle_options.format = formats[0];
            }
            // --write-exports[=FILE]: set `main`, `module`, `types` and `exports` in the package.json (or FILE) to the files this build wrote.
            arg if arg == "--write-exports" || arg.starts_with("--write-exports=") => {
                write_exports = Some(arg.strip_prefix("--write-exports=").map_or("package.json".to_string(), |f| f.to_string()));
            }
            // --preserve-modules [--preserve-modules-root DIR]: a library written as one file for each module.
            "--preserve-modules" => bundle_options.preserve_modules = true,
            // --no-bundle: each file by itself, with its imports as they are written.
            "--no-bundle" => options.alone = true,
            // --stdin FILE: an entry whose text is on standard input; FILE names it, and says where its imports are looked for.
            arg if arg == "--stdin" || arg.starts_with("--stdin=") => match arg.split_once('=').map(|(_, file)| file.to_string()).or_else(|| it.next().cloned()) {
                Some(file) if options.typed.is_none() => {
                    let mut text = String::new();
                    if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut text) {
                        eprintln!("error: --stdin: {e}");
                        return Done::Exit(ExitCode::FAILURE);
                    }
                    // (`--stdin NAME=FILE`, as with an entry.)
                    let file = match file.split_once('=').filter(|(name, _)| !name.is_empty()) {
                        Some((name, file)) => {
                            bundle_options.entry_bases.resize(entries.len(), None);
                            bundle_options.entry_bases.push(Some(name.to_string()));
                            file.to_string()
                        }
                        None => file,
                    };
                    let path = rathkit_pack::resolve::normalize(&working_dir().join(&file));
                    // (By the real name of its folder, as the modules beside it are named.)
                    let real = path.parent().and_then(|dir| std::fs::canonicalize(dir).ok()).map(|dir| rathkit_pack::resolve::without_verbatim_prefix(&dir));
                    let path = real.zip(path.file_name()).map(|(dir, name)| dir.join(name)).unwrap_or(path);
                    entries.push(path.to_string_lossy().into_owned());
                    options.typed = Some(std::sync::Arc::new((path, text)));
                }
                _ => {
                    eprintln!("error: --stdin needs a file name, once: --stdin src/main.ts");
                    return Done::Exit(ExitCode::from(2));
                }
            },
            // Of such a library: each file imports its own style sheet, and `Counter.vue` becomes `Counter.js`.
            "--css-imports" => bundle_options.css_imports = true,
            arg if arg == "--module-names" || arg.starts_with("--module-names=") => match arg.split_once('=').map(|(_, value)| value).or_else(|| it.next().map(String::as_str)) {
                Some("short") => bundle_options.short_files = true,
                Some("full") => bundle_options.short_files = false,
                _ => {
                    eprintln!("error: --module-names is 'full' (Counter.vue.js) or 'short' (Counter.js)");
                    return Done::Exit(ExitCode::from(2));
                }
            },
            arg if arg == "--preserve-modules-root" || arg.starts_with("--preserve-modules-root=") => {
                let value = if arg == "--preserve-modules-root" { it.next().cloned().unwrap_or_default() } else { arg["--preserve-modules-root=".len()..].to_string() };
                if value.is_empty() {
                    eprintln!("error: --preserve-modules-root needs a folder");
                    return Done::Exit(ExitCode::from(2));
                }
                bundle_options.preserve_modules = true;
                preserve_root = Some(value);
            }
            // --exports auto|named: how an entry written as CommonJS hands out its exports (auto: a default alone is module.exports).
            arg if arg == "--exports" || arg.starts_with("--exports=") => {
                let value = if arg == "--exports" { it.next().cloned().unwrap_or_default() } else { arg["--exports=".len()..].to_string() };
                bundle_options.cjs_exports = match value.as_str() {
                    "auto" => rathkit_pack::bundle::CjsExports::Auto,
                    "named" => rathkit_pack::bundle::CjsExports::Named,
                    other => {
                        eprintln!("error: --exports is auto or named, not '{other}'");
                        return Done::Exit(ExitCode::from(2));
                    }
                };
                exports_given = true;
            }
            "--global-name" => bundle_options.global_name = it.next().cloned(),
            "--global" => {
                // SPECIFIER=GLOBAL: the external module `react` is the global `React`.
                if let Some((spec, global)) = it.next().and_then(|a| a.split_once('=')) {
                    bundle_options.globals.push((spec.to_string(), global.to_string()));
                }
            }
            // KEY=VALUE: the expression KEY (a global name or a chain like process.env.NODE_ENV)
            // is replaced by VALUE (a constant, a name, or an expression); `--define:KEY=VALUE` works too.
            arg if arg == "--define" || arg.starts_with("--define:") => {
                let spec = if arg == "--define" { it.next().cloned() } else { Some(arg["--define:".len()..].to_string()) };
                match spec.as_deref().and_then(|s| s.split_once('=')).map(|(k, v)| rathkit_pack::define::Define::parse(k, v)) {
                    Some(Ok(define)) => {
                        cli_defines.push(define.clone());
                        options.defines.add(define)
                    }
                    Some(Err(message)) => {
                        eprintln!("error: --define: {message}");
                        return Done::Exit(ExitCode::from(2));
                    }
                    None => {
                        eprintln!("error: --define needs KEY=VALUE");
                        return Done::Exit(ExitCode::from(2));
                    }
                }
            }
            // .ext=NAME: files with this extension are loaded as NAME (js, jsx, ts, tsx, json, text, base64, dataurl, binary, file, copy, empty, css, local-css, default).
            arg if arg == "--loader" || arg.starts_with("--loader:") => {
                let spec = if arg == "--loader" { it.next().cloned() } else { Some(arg["--loader:".len()..].to_string()) };
                match spec.as_deref().and_then(|s| s.split_once('=')) {
                    Some((ext, name)) => {
                        let ext = format!(".{}", ext.trim_start_matches('.').to_ascii_lowercase());
                        // (The last word on an extension counts.)
                        options.loaders.retain(|(e, _)| *e != ext);
                        options.languages.retain(|(e, _)| *e != ext);
                        match (rathkit_pack::loader::Loader::parse(name), rathkit_pack::loader::Language::parse(name)) {
                            (Some(loader), _) => options.loaders.push((ext, loader)),
                            (_, Some(language)) => options.languages.push((ext, language)),
                            _ if name == "default" => {}
                            _ => {
                                eprintln!("error: --loader: '{name}' is not a loader (js, jsx, ts, tsx, json, text, base64, dataurl, binary, file, copy, empty, css, local-css, default)");
                                return Done::Exit(ExitCode::from(2));
                            }
                        }
                    }
                    None => {
                        eprintln!("error: --loader needs .ext=name");
                        return Done::Exit(ExitCode::from(2));
                    }
                }
            }
            "--asset-names" => options.asset_names = it.next().cloned().unwrap_or_default(),
            // --css-module-names='[name]__[local]': what the classes of CSS modules are called in the page.
            arg if arg == "--css-module-names" || arg.starts_with("--css-module-names=") => {
                let value = if arg == "--css-module-names" { it.next().cloned().unwrap_or_default() } else { arg["--css-module-names=".len()..].to_string() };
                if value.matches("[local]").count() != 1 {
                    eprintln!("error: --css-module-names needs [local], which stands for the name of the class, once; [name] is the file and [hash] tells files apart");
                    return Done::Exit(ExitCode::from(2));
                }
                options.css_module_names = Some(value);
            }
            "--public-path" => {
                options.public_path = it.next().cloned().unwrap_or_default();
                public_path_given = true;
            }
            "--preserve-symlinks" => options.resolve.preserve_symlinks = true,
            // --target=es2020: the version of JavaScript the output may use; newer syntax is rewritten, or refused.
            arg if arg == "--target" || arg.starts_with("--target=") => {
                let value = if arg == "--target" { it.next().cloned().unwrap_or_default() } else { arg["--target=".len()..].to_string() };
                match rathkit_pack::target::Target::parse(&value) {
                    Ok(target) => {
                        bundle_options.target = target;
                        target_given = true;
                    }
                    Err(message) => {
                        eprintln!("error: --target: {message}");
                        return Done::Exit(ExitCode::from(2));
                    }
                }
            }
            // --supported:async-await=false: one feature the output may use, or not, whatever the target says.
            arg if arg == "--supported" || arg.starts_with("--supported:") => {
                let spec = if arg == "--supported" { it.next().cloned().unwrap_or_default() } else { arg["--supported:".len()..].to_string() };
                match spec.split_once('=') {
                    Some((name, value @ ("true" | "false"))) => supported.push((name.to_string(), value == "true")),
                    _ => {
                        eprintln!("error: --supported takes a feature and true or false, such as --supported:async-await=false");
                        return Done::Exit(ExitCode::from(2));
                    }
                }
            }
            // --browserslist='chrome >= 80, ie 11': the queries to use when --target is not given (otherwise the project's are read).
            arg if arg == "--browserslist" || arg.starts_with("--browserslist=") => {
                browserslist_queries = Some(if arg == "--browserslist" { it.next().cloned().unwrap_or_default() } else { arg["--browserslist=".len()..].to_string() });
            }
            // --tsconfig-raw='{"compilerOptions":{...}}': a tsconfig given as text, which is used instead of any tsconfig.json.
            arg if arg == "--tsconfig-raw" || arg.starts_with("--tsconfig-raw=") => {
                tsconfig_raw = if arg == "--tsconfig-raw" { it.next().cloned() } else { Some(arg["--tsconfig-raw=".len()..].to_string()) };
            }
            // --inject:FILE: what FILE exports stands in for the globals of those names, in every module that uses one.
            arg if arg == "--inject" || arg.starts_with("--inject:") => {
                let file = if arg == "--inject" { it.next().cloned().unwrap_or_default() } else { arg["--inject:".len()..].to_string() };
                if file.is_empty() {
                    eprintln!("error: --inject needs a file");
                    return Done::Exit(ExitCode::from(2));
                }
                inject_files.push(file);
            }
            // What becomes of /*! ... */, @license and @preserve comments when minifying: eof (the default), none, linked, external.
            arg if arg == "--legal-comments" || arg.starts_with("--legal-comments=") => {
                let value = if arg == "--legal-comments" { it.next().cloned().unwrap_or_default() } else { arg["--legal-comments=".len()..].to_string() };
                bundle_options.legal_comments = match value.as_str() {
                    "eof" => rathkit_pack::legal::LegalComments::Eof,
                    "none" => rathkit_pack::legal::LegalComments::None,
                    "linked" => rathkit_pack::legal::LegalComments::Linked,
                    "external" => rathkit_pack::legal::LegalComments::External,
                    other => {
                        eprintln!("error: --legal-comments is eof, none, linked or external, not '{other}'");
                        return Done::Exit(ExitCode::from(2));
                    }
                };
            }
            // Templates for the names of files: [name] and [hash] (a hash of what is in the file and what it loads).
            arg if arg == "--entry-names" || arg == "--chunk-names" || arg.starts_with("--entry-names=") || arg.starts_with("--chunk-names=") => {
                let entry = arg.starts_with("--entry-names");
                let value = match arg.split_once('=') {
                    Some((_, v)) => v.to_string(),
                    None => it.next().cloned().unwrap_or_default(),
                };
                if value.is_empty() || value.contains("[dir]") {
                    eprintln!("error: {} needs a template such as [name]-[hash] or js/[name] ([dir] is not supported: name the entry with its folder, as pages/home=src/home.js),", if entry { "--entry-names" } else { "--chunk-names" });
                    return Done::Exit(ExitCode::from(2));
                }
                if entry {
                    bundle_options.entry_template = Some(value);
                } else {
                    bundle_options.chunk_template = Some(value);
                }
            }
            // --out-extension:.js=.mjs
            arg if arg == "--out-extension" || arg.starts_with("--out-extension:") => {
                let spec = if arg == "--out-extension" { it.next().cloned() } else { Some(arg["--out-extension:".len()..].to_string()) };
                match spec.as_deref().and_then(|v| v.split_once('=')) {
                    Some((from @ (".js" | ".css"), to)) if to.starts_with('.') && !to.contains(['/', '\\']) => bundle_options.out_extensions.push((from.to_string(), to.to_string())),
                    _ => {
                        eprintln!("error: --out-extension is .js=.EXT or .css=.EXT");
                        return Done::Exit(ExitCode::from(2));
                    }
                }
            }
            // --pure:NAME: calls of NAME (a name, or a chain such as styled.div) are free of effects, so an unused one is removed.
            arg if arg == "--pure" || arg.starts_with("--pure:") => {
                let name = if arg == "--pure" { it.next().cloned().unwrap_or_default() } else { arg["--pure:".len()..].to_string() };
                if name.is_empty() {
                    eprintln!("error: --pure needs a name");
                    return Done::Exit(ExitCode::from(2));
                }
                options.pure_calls.push(name);
            }
            // --dts [--dts-dir=DIR]: declaration files for the entries, written with the project's TypeScript.
            "--dts" => dts = true,
            "--dts-bundle" => {
                dts = true;
                dts_bundle = true;
            }
            arg if arg == "--dts-dir" || arg.starts_with("--dts-dir=") => {
                dts = true;
                dts_dir = if arg == "--dts-dir" { it.next().cloned() } else { Some(arg["--dts-dir=".len()..].to_string()) };
            }
            // --list-files=FILE: every file the build wrote, one absolute path to a line (the Node API's `files`).
            arg if arg == "--list-files" || arg.starts_with("--list-files=") => {
                list_files = if arg == "--list-files" { it.next().cloned() } else { Some(arg["--list-files=".len()..].to_string()) };
            }
            // --depfile=FILE: every file the build looked at, those that were not there included (see `rathkit_pack::reads`).
            arg if arg == "--depfile" || arg.starts_with("--depfile=") => {
                depfile = if arg == "--depfile" { it.next().cloned() } else { Some(arg["--depfile=".len()..].to_string()) };
                rathkit_pack::reads::enable();
            }
            arg if arg == "--metafile" || arg.starts_with("--metafile=") => {
                metafile = if arg == "--metafile" { it.next().cloned() } else { Some(arg["--metafile=".len()..].to_string()) };
            }
            // --drop:console, --drop:debugger and --drop:NAME, for the calls of a global (also --drop console).
            arg if arg == "--drop" || arg.starts_with("--drop:") => {
                let what = if arg == "--drop" { it.next().cloned().unwrap_or_default() } else { arg["--drop:".len()..].to_string() };
                match what.as_str() {
                    "console" => options.dropped.console = true,
                    "debugger" => options.dropped.debugger = true,
                    name if !name.split('.').all(rathkit_pack::bundle::is_identifier_name) => {
                        eprintln!("error: --drop needs console, debugger or the name of a function, and not '{name}'");
                        return Done::Exit(ExitCode::from(2));
                    }
                    name => options.dropped.calls.push(name.to_string()),
                }
            }
            // --drop-labels=DEV,TEST: statements with these labels.
            arg if arg == "--drop-labels" || arg.starts_with("--drop-labels=") => {
                let labels = if arg == "--drop-labels" { it.next().cloned().unwrap_or_default() } else { arg["--drop-labels=".len()..].to_string() };
                options.dropped.labels.extend(labels.split(',').map(str::trim).filter(|label| !label.is_empty()).map(str::to_string));
            }
            // Text before and after the code of every file: --banner:js=TEXT, --banner:css=TEXT, --banner=TEXT (script), and the same for --footer.
            arg if arg == "--banner" || arg == "--footer" || arg.starts_with("--banner:") || arg.starts_with("--footer:") || arg.starts_with("--banner=") || arg.starts_with("--footer=") => {
                let banner = arg.starts_with("--banner");
                let rest = &arg[8..];
                let (kind, value) = match rest.split_once('=') {
                    Some((kind, value)) => (kind.trim_start_matches(':'), value.to_string()),
                    None => (rest.trim_start_matches(':'), it.next().cloned().unwrap_or_default()),
                };
                let slot = match (banner, kind) {
                    (true, "" | "js") => &mut bundle_options.banner_js,
                    (true, "css") => &mut bundle_options.banner_css,
                    (false, "" | "js") => &mut bundle_options.footer_js,
                    (false, "css") => &mut bundle_options.footer_css,
                    _ => {
                        eprintln!("error: {} is for js or css files, not '{kind}'", &arg[..8]);
                        return Done::Exit(ExitCode::from(2));
                    }
                };
                *slot = Some(value);
            }
            // esbuild's spelling: --packages=external leaves every package out, --packages=bundle (the default) puts them in.
            arg if arg == "--packages" || arg.starts_with("--packages=") => {
                let value = if arg == "--packages" { it.next().cloned().unwrap_or_default() } else { arg["--packages=".len()..].to_string() };
                match value.as_str() {
                    "external" => options.packages_external = true,
                    "bundle" => options.packages_external = false,
                    other => {
                        eprintln!("error: --packages is external or bundle, not '{other}'");
                        return Done::Exit(ExitCode::from(2));
                    }
                }
            }
            arg if arg == "--resolve-extensions" || arg.starts_with("--resolve-extensions=") => {
                let value = if arg == "--resolve-extensions" { it.next().cloned().unwrap_or_default() } else { arg["--resolve-extensions=".len()..].to_string() };
                let list: Vec<String> = value.split(',').map(str::trim).filter(|e| !e.is_empty()).map(|e| if e.starts_with('.') { e.to_string() } else { format!(".{e}") }).collect();
                if list.is_empty() {
                    eprintln!("error: --resolve-extensions needs a list such as .ts,.js");
                    return Done::Exit(ExitCode::from(2));
                }
                options.resolve.extensions = list;
            }
            "--env-dir" => env_dir = it.next().cloned(),
            "--env-prefix" => env_prefixes.extend(it.next().cloned()),
            "--no-env-files" => env_files = false,
            "--decorator-metadata" => options.decorator_metadata = true,
            "--experimental-decorators" => options.experimental_decorators = true,
            "--interop" => {
                bundle_options.interop = match it.next().map(String::as_str) {
                    Some("auto") => rathkit_pack::bundle::Interop::Auto,
                    Some("default") => rathkit_pack::bundle::Interop::Default,
                    Some("compat") => rathkit_pack::bundle::Interop::Compat,
                    _ => {
                        eprintln!("error: --interop is `auto`, `default` or `compat`");
                        return Done::Exit(ExitCode::from(2));
                    }
                };
            }
            "--strict-null-checks" => options.strict_null_checks = true,
            "--alias" => {
                // NAME=PATH: the name, and anything below it, resolves to the path.
                if let Some((name, target)) = it.next().and_then(|a| a.split_once('=')) {
                    let target = std::path::absolute(target).unwrap_or_else(|_| target.into());
                    options.resolve.alias.push(rathkit_pack::resolve::Alias { pattern: name.to_string(), replacements: vec![target.to_string_lossy().into_owned()], exact_only: false });
                }
            }
            "--jsx" => {
                let mode = it.next().map_or("automatic", |mode| mode.as_str());
                (options.jsx.automatic, options.jsx.preserve) = (!matches!(mode, "classic" | "preserve"), mode == "preserve");
            }
            "--jsx-dev" => {
                options.jsx.automatic = true;
                options.jsx.dev = true;
            }
            "--jsx-import-source" => options.jsx.import_source = it.next().cloned().unwrap_or_default(),
            "--jsx-factory" => options.jsx.factory = it.next().cloned().unwrap_or_default(),
            "--jsx-fragment" => options.jsx.fragment = it.next().cloned().unwrap_or_default(),
            "--main-field" => {
                if !main_fields_set {
                    options.resolve.main_fields.clear();
                    main_fields_set = true;
                }
                options.resolve.main_fields.extend(it.next().cloned());
            }
            // A word that starts with a dash and is not an option is a mistake (a typo, or an option this program does not have): it is not a file.
            arg if arg.starts_with('-') && arg.len() > 1 => {
                if matches!(arg, "--help" | "-h") {
                    return Done::Exit(help(&rathkit_pack::help::options(serve)));
                }
                let meant = rathkit_pack::help::nearest(arg).map_or(String::new(), |name| format!("; did you mean {name}?"));
                eprintln!("error: unknown option {arg}{meant} (`rkp {} --help` lists the options)", if serve { "serve" } else { "bundle" });
                return Done::Exit(ExitCode::from(2));
            }
            // `pages/home=src/home.js`: the entry and the name its files get (a file whose own name has a `=` in it is that file).
            _ => match arg.split_once('=').filter(|(name, file)| !name.is_empty() && !file.is_empty() && !std::path::Path::new(arg).exists()) {
                Some((name, file)) => {
                    bundle_options.entry_bases.resize(entries.len(), None);
                    bundle_options.entry_bases.push(Some(name.to_string()));
                    entries.push(file.to_string());
                }
                None => entries.push(arg.clone()),
            },
        }
    }
    if !kept_names.is_empty() {
        // (The command line is read once in the life of the program.)
        bundle_options.minify.reserved = Box::leak(std::mem::take(&mut kept_names).into_boxed_slice());
    }
    if options.alone {
        if serve || watch || bundle_options.preserve_modules {
            eprintln!("error: --no-bundle compiles files once, each by itself; it does not go with serve, --watch and --preserve-modules");
            return Done::Exit(ExitCode::from(2));
        }
        // (What nothing in it uses may be for others, unless they cannot see it.)
        options.keeps_names = !bundle_options.minify.top_level;
        treeshake &= bundle_options.minify.syntax;
    }
    let cwd = working_dir();
    // No --target: the project's browserslist (a variable, a file, or package.json) says which engines the output must run in.
    if !target_given {
        let env = std::env::var("BROWSERSLIST_ENV").or_else(|_| std::env::var("NODE_ENV")).unwrap_or_else(|_| "production".to_string());
        let from = entries.first().map(|e| rathkit_pack::graph::absolute(&cwd, e)).and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| cwd.clone());
        let variable = std::env::var("BROWSERSLIST").ok();
        let found = browserslist_queries.clone().map(|q| Ok(Some(rathkit_pack::browserslist::Found { queries: vec![q], origin: "--browserslist".to_string() }))).unwrap_or_else(|| rathkit_pack::browserslist::read_project(&from, &env, variable.as_deref()));
        match found {
            Ok(Some(found)) => match rathkit_pack::browserslist::to_target(&found.queries).and_then(|t| rathkit_pack::target::Target::parse(&t)) {
                Ok(target) => bundle_options.target = target,
                // The project's own queries may need data this program lacks (`defaults`): the build goes on with nothing rewritten,
                // as it did before browserslist was read. A query given with --browserslist is an error.
                Err(message) if browserslist_queries.is_none() => eprintln!("warning: browserslist from {}: {message}; the output is not rewritten for it", found.origin),
                Err(message) => {
                    eprintln!("error: browserslist from {}: {message}", found.origin);
                    return Done::Exit(ExitCode::from(2));
                }
            },
            Ok(None) => {}
            Err(message) => {
                eprintln!("error: browserslist: {message}");
                return Done::Exit(ExitCode::from(2));
            }
        }
    }
    for (name, value) in &supported {
        if let Err(message) = bundle_options.target.set_supported(name, *value) {
            eprintln!("error: --supported: {message}");
            return Done::Exit(ExitCode::from(2));
        }
    }
    // Entries with names are files of their own, named so.
    if !bundle_options.entry_bases.is_empty() && outfile.is_none() && !serve {
        if bundle_options.entry_template.is_none() {
            bundle_options.entry_template = Some("[name]".to_string());
        }
        if entries.len() > 1 && bundle_options.format == rathkit_pack::bundle::Format::Esm {
            bundle_options.splitting = true;
        }
    }
    // An Rslib config is a build for each of its libraries: the config says how, and each is started by the first (see rslib.mjs).
    if config_path.as_deref().and_then(|c| std::path::Path::new(c).file_name()).is_some_and(|n| n.to_string_lossy().starts_with("rslib.config.")) && std::env::var_os("RATHKIT_RSLIB").is_none() {
        if serve || watch || ssr || environment.is_some() || outfile.is_some() || !entries.is_empty() {
            eprintln!("error: the libraries of an Rslib config have their own entries and folders: no entry, --outfile, --ssr, --environment, watch or serve with it");
            return Done::Exit(ExitCode::from(2));
        }
        app = true;
    }
    if options.jsx.preserve {
        if bundle_options.minify.any() || serve {
            eprintln!("error: --jsx=preserve is for a library that is built again by who uses it: not with --minify, and not for the development server");
            return Done::Exit(ExitCode::from(2));
        }
        (options.jsx.automatic, options.jsx.dev, options.jsx.factory, options.jsx.fragment) = (false, false, String::new(), String::new());
    }
    if bundle_options.css_imports && !bundle_options.preserve_modules {
        eprintln!("error: --css-imports needs --preserve-modules");
        return Done::Exit(ExitCode::from(2));
    }
    if app && (serve || watch || ssr || environment.is_some() || outfile.is_some() || !entries.is_empty()) {
        eprintln!("error: --app builds every environment of the config from the entries it names: no entry, --outfile, --ssr, --environment, watch or serve with it");
        return Done::Exit(ExitCode::from(2));
    }
    // (An environment of Rsbuild is a configuration of its own, and may be one for the browser.)
    let of_rsbuild = config_path.as_deref().and_then(|c| std::path::Path::new(c).file_name()).is_some_and(|n| n.to_string_lossy().starts_with("rsbuild.config."));
    if serve && (ssr || environment.is_some() && !of_rsbuild) {
        eprintln!("error: --ssr and --environment are for a build; the development server runs the program for the browser");
        return Done::Exit(ExitCode::from(2));
    }
    let mut restart_files: Vec<std::path::PathBuf> = Vec::new();
    for file in &inject_files {
        match rathkit_pack::graph::Inject::read(&rathkit_pack::graph::absolute(&cwd, file)) {
            Ok(inject) => options.inject.push(inject),
            Err(message) => {
                eprintln!("error: --inject: {message}");
                return Done::Exit(ExitCode::from(2));
            }
        }
    }
    // A build is `production` and the dev server `development`, unless --mode says otherwise.
    if mode.is_empty() {
        mode = if serve { "development" } else { "production" }.to_string();
    }
    let mut tsconfig_has_jsx = false;
    if watch {
        rathkit_pack::reads::remember_from(rathkit_pack::watch::file_clock());
    }
    if let Some(text) = &tsconfig_raw {
        match rathkit_pack::tsconfig::TsConfig::raw(&rathkit_pack::resolve::RealFs::new(), text, &cwd) {
            Ok(config) => {
                tsconfig_has_jsx = config.jsx.is_some();
                config.apply(&mut options);
            }
            Err(message) => {
                eprintln!("error: --tsconfig-raw: {message}");
                return Done::Exit(ExitCode::from(2));
            }
        }
    } else if use_tsconfig {
        let found = match &tsconfig_path {
            Some(path) => Some(std::path::absolute(path).unwrap_or_else(|_| path.into())),
            None => cwd.ancestors().map(|d| d.join("tsconfig.json")).find(|p| rathkit_pack::reads::is_file(p)),
        };
        restart_files.extend(found);
        let fs = rathkit_pack::resolve::RealFs::new();
        let config = match &tsconfig_path {
            Some(path) => rathkit_pack::tsconfig::TsConfig::load(&fs, &std::path::absolute(path).unwrap_or_else(|_| path.into())),
            None => rathkit_pack::tsconfig::TsConfig::find(&fs, &cwd),
        };
        if let Some(config) = config {
            tsconfig_has_jsx = config.jsx.is_some();
            config.apply(&mut options);
        }
    }
    // Plugins: a config file that lists them, named or found next to the project.
    let config_file: Option<String> = match (&config_path, use_config) {
        (Some(path), _) => Some(path.clone()),
        (None, true) => ["rathkit.config.mjs", "rathkit.config.js", "rathkit.config.cjs", ".parcelrc"].iter().find(|f| rathkit_pack::reads::is_file(&cwd.join(f))).map(|f| f.to_string()),
        (None, false) => None,
    };
    // (Node reads the file itself. What is in it now is for telling whether it changes after that.)
    if let Some(file) = config_file.as_ref().filter(|_| watch) {
        let _ = rathkit_pack::reads::read(&cwd.join(file));
    }
    // Vite reads `paths` and `baseUrl` of a tsconfig.json only when told to (`resolve.tsconfigPaths`, or the plugin vite-tsconfig-paths). They
    // work here either way, but a file that `baseUrl` finds does not take the place of an installed package.
    if let Some(file) = config_file.as_ref().filter(|_| options.resolve.base_url.is_some()) {
        let is_vite = std::path::Path::new(file).file_name().is_some_and(|n| n.to_string_lossy().starts_with("vite.config."));
        options.resolve.base_url_last = is_vite && !std::fs::read_to_string(cwd.join(file)).is_ok_and(|t| t.contains("tsconfigPaths") || t.contains("tsconfig-paths"));
    }
    // No config, but a PostCSS configuration or a Sass, Less or Stylus compiler in the project: the host runs for the style sheets.
    let implicit_host = config_file.is_none() && use_config && rathkit_pack::plugins::needs_style_host(&cwd);
    let plugin_host = match (&config_file, implicit_host) {
        (Some(_), _) | (None, true) => {
            let file = config_file.as_deref();
            let info = rathkit_pack::plugins::CliInfo {
                entries: entries.clone(),
                outdir: outdir.clone(),
                outfile: outfile.clone(),
                format: match bundle_options.format {
                    _ if bundle_options.universal == Some(rathkit_pack::bundle::Universal::Umd) => "umd",
                    _ if bundle_options.universal == Some(rathkit_pack::bundle::Universal::Amd) => "amd",
                    rathkit_pack::bundle::Format::Esm => "es",
                    rathkit_pack::bundle::Format::Cjs => "cjs",
                    rathkit_pack::bundle::Format::Iife => "iife",
                }
                .to_string(),
                minify: bundle_options.minify.whitespace || bundle_options.minify.identifiers || bundle_options.minify.syntax,
                sourcemap: bundle_options.sourcemap != rathkit_pack::bundle::SourceMapMode::None,
                splitting: bundle_options.splitting,
                external: options.external.clone(),
                loaders: options.loaders.iter().map(|(e, l)| (e.clone(), format!("{l:?}").to_ascii_lowercase())).collect(),
                platform_browser: !options.node_builtins,
                mode: mode.clone(),
                ssr,
                environment: environment.clone(),
                app: app.then(|| args.to_vec()),
                real_federation_plugin,
                serve,
                public_path: options.public_path.clone(),
            };
            match rathkit_pack::plugins::PluginHost::start(&cwd, file, &info) {
                Ok(host) => Some(host),
                Err(message) => {
                    eprintln!("error: {message}");
                    return Done::Exit(ExitCode::FAILURE);
                }
            }
        }
        (None, false) => None,
    };
    if let Some(host) = &plugin_host {
        if host.info.for_browser {
            options.node_builtins = false;
        }
        // The config's aliases are looked up by the plugin that resolves them; here they are for the patterns of `import.meta.glob`.
        for (name, target) in &host.info.aliases {
            options.resolve.alias.push(rathkit_pack::resolve::Alias { pattern: name.clone(), replacements: vec![target.clone()], exact_only: false });
        }
        // The config's definitions come first, so `--define` on the command line wins.
        for (key, value) in &host.info.define {
            match rathkit_pack::define::Define::parse(key, value) {
                Ok(define) => options.defines.add(define),
                Err(message) => eprintln!("warning: define {key}: {message}"),
            }
        }
        for define in &cli_defines {
            options.defines.add(define.clone());
        }
        // The JSX settings of a Vite config win over tsconfig.json, as in Vite, and those of the command line over both.
        if !std::env::args().any(|a| a.starts_with("--jsx")) {
            let jsx = &host.info.jsx;
            // A factory alone means the classic form, unless tsconfig.json says which form it is.
            if let Some(automatic) = jsx.automatic.or((jsx.factory.is_some() && !tsconfig_has_jsx).then_some(false)) {
                options.jsx.automatic = automatic;
            }
            for (to, from) in [(&mut options.jsx.import_source, &jsx.import_source), (&mut options.jsx.factory, &jsx.factory), (&mut options.jsx.fragment, &jsx.fragment)] {
                if let Some(value) = from {
                    to.clone_from(value);
                }
            }
        }
        // Where plugins have the resolver look: conditions and package.json fields (a `svelte` field, a `svelte` condition).
        for condition in &host.info.conditions {
            if !options.resolve.conditions.contains(condition) {
                options.resolve.conditions.push(condition.clone());
            }
        }
        for (position, field) in host.info.main_fields.iter().enumerate() {
            if !options.resolve.main_fields.contains(field) {
                options.resolve.main_fields.insert(position.min(options.resolve.main_fields.len()), field.clone());
            }
        }
        // webpack's `resolve.extensions`, unless the command line gave its own; `...` is the default list.
        if !host.info.extensions.is_empty() && options.resolve.extensions == rathkit_pack::resolve::ResolveOptions::default().extensions {
            let defaults = options.resolve.extensions.clone();
            options.resolve.extensions = host.info.extensions.iter().flat_map(|e| if e == "..." { defaults.clone() } else { vec![e.clone()] }).collect();
        }
        // webpack's `devtool` and `output.publicPath`, unless the command line gave them.
        if bundle_options.sourcemap == rathkit_pack::bundle::SourceMapMode::None {
            match host.info.sourcemap.as_deref() {
                Some("linked") => bundle_options.sourcemap = rathkit_pack::bundle::SourceMapMode::Linked,
                Some("inline") => bundle_options.sourcemap = rathkit_pack::bundle::SourceMapMode::Inline,
                Some("external") => bundle_options.sourcemap = rathkit_pack::bundle::SourceMapMode::External,
                _ => {}
            }
        }
        if !public_path_given {
            if let Some(path) = &host.info.public_path {
                options.public_path = path.clone();
            }
        }
        options.public_path_given = public_path_given;
        // (Only a page's build: a server has no document to put a link in.)
        bundle_options.load_sheets = host.info.loads_sheets && !host.info.server;
        if entries.is_empty() {
            entries = host.info.input.clone();
            if !host.info.input_names.is_empty() {
                bundle_options.entry_bases = host.info.input_names.iter().cloned().map(Some).collect();
            }
        }
        // The format of an environment, and whether all of it is one file.
        if let Some(format) = host.info.format.as_deref().filter(|_| !format_given) {
            formats = vec![match format {
                "cjs" | "umd" | "amd" => rathkit_pack::bundle::Format::Cjs,
                "iife" => rathkit_pack::bundle::Format::Iife,
                _ => rathkit_pack::bundle::Format::Esm,
            }];
            bundle_options.format = formats[0];
            bundle_options.universal = match format {
                "umd" => Some(rathkit_pack::bundle::Universal::Umd),
                "amd" => Some(rathkit_pack::bundle::Universal::Amd),
                _ => None,
            };
            if formats[0] == rathkit_pack::bundle::Format::Iife || bundle_options.universal.is_some() {
                bundle_options.splitting = false;
            }
        }
        if bundle_options.global_name.is_none() && (bundle_options.format == rathkit_pack::bundle::Format::Iife || bundle_options.universal.is_some()) {
            bundle_options.global_name = host.info.global_name.clone();
        }
        if host.info.one_file {
            bundle_options.splitting = false;
        }
        bundle_options.unread_entries = host.info.unread_entries;
        if host.info.default_alone {
            bundle_options.cjs_exports = rathkit_pack::bundle::CjsExports::Auto;
        }
        bundle_options.guess_globals = host.info.builds_urls;
        for (spec, name) in &host.info.globals {
            if !bundle_options.globals.iter().any(|(other, _)| other == spec) {
                bundle_options.globals.push((spec.clone(), name.clone()));
            }
        }
        bundle_options.css_minify = host.info.css_minify;
        // What the command line says counts for all of it, and a browserslist is asked before the default of Vite.
        if !target_given {
            let parse = |text: &str| rathkit_pack::target::Target::parse(text).map_err(|message| eprintln!("warning: build.target: {message}; it is left out")).ok();
            if let Some(mut target) = host.info.target.as_deref().and_then(parse) {
                for (name, value) in &supported {
                    let _ = target.set_supported(name, *value);
                }
                bundle_options.target = target;
            }
            if !host.info.default_target || bundle_options.target == rathkit_pack::target::Target::ESNEXT {
                bundle_options.css_target = host.info.css_target.as_deref().and_then(parse);
            }
        }
        // (A page has the sheets of its scripts put in it.)
        bundle_options.one_sheet = host.info.one_sheet && !entries.iter().any(|e| e.to_ascii_lowercase().ends_with(".html"));
        bundle_options.load_sheets &= !bundle_options.one_sheet;
        // The patterns of the config, where the command line has none.
        let given = bundle_options.entry_template.is_some() || bundle_options.chunk_template.is_some();
        if !given && (host.info.asks_names || host.info.names.iter().any(Option::is_some)) {
            let [entry, chunk, asset] = host.info.names.clone();
            bundle_options.whole_names = true;
            bundle_options.entry_template = entry;
            bundle_options.chunk_template = chunk;
            if let Some(asset) = asset {
                options.asset_names = asset.clone();
                bundle_options.css_template = Some(asset);
            }
            let [first, css, css_later] = host.info.more_names.clone();
            bundle_options.first_template = first;
            bundle_options.css_template = css.or(bundle_options.css_template);
            bundle_options.css_later_template = css_later;
            if host.info.asks_names {
                let (chunks, sheets) = (host.clone(), host.clone());
                bundle_options.namer = Some(std::sync::Arc::new(move |info| chunks.chunk_file_name(info)));
                bundle_options.css_namer = Some(std::sync::Arc::new(move |name| sheets.asset_file_name(name, None)));
            }
        }
        options.plugins = Some(host.clone());
    }
    if app {
        let Some(host) = plugin_host.as_ref().filter(|_| config_file.is_some()) else {
            eprintln!("error: --app builds the environments of a Vite config: give the config with --config");
            return Done::Exit(ExitCode::from(2));
        };
        let built = host.build_app();
        host.shutdown();
        return Done::Exit(match built {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::FAILURE
            }
        });
    }
    if environment.is_some() && config_file.is_none() {
        eprintln!("error: --environment names an environment of a Vite config: give the config with --config");
        return Done::Exit(ExitCode::from(2));
    }
    bundle_options.marked_default = plugin_host.as_ref().is_some_and(|h| h.info.marked_default);
    // A program for a server (`--ssr`, or an environment that is one): Node's exports of a package, and nothing for a page.
    options.server = plugin_host.as_ref().filter(|h| !h.info.style_only).map_or(ssr, |h| h.info.server);
    if options.server {
        if let Some(page) = entries.iter().find(|e| e.to_ascii_lowercase().ends_with(".html")) {
            eprintln!("error: a server build starts from a script, not from a page ({page})");
            return Done::Exit(ExitCode::from(2));
        }
        // Into a folder, the program is named after its entry and `import()` makes files of their own, as in Vite.
        if outfile.is_none() && outdir.is_some() && formats == [rathkit_pack::bundle::Format::Esm] {
            bundle_options.splitting = true;
        }
        bundle_options.emit_assets = plugin_host.as_ref().is_some_and(|h| h.info.emit_assets);
        bundle_options.opens_files = bundle_options.emit_assets;
        // (A list of the config's own takes the place of this one, as in Vite.)
        if plugin_host.as_ref().is_none_or(|h| h.info.conditions.is_empty()) && !options.resolve.conditions.iter().any(|c| c == "node") {
            options.resolve.conditions.push("node".to_string());
        }
    }
    // A worker is a program of a page, also when it is a server's code that starts it.
    let mut worker_options = options.server.then(|| (options.defines.clone(), options.resolve.conditions.iter().filter(|c| *c != "node").cloned().chain(["browser".to_string()]).collect::<Vec<_>>()));
    {
        // `import.meta.env`: the mode, the base, and the `.env` files' names that start with a prefix; a --define of the same expression wins.
        let prefixes = if env_prefixes.is_empty() { vec!["VITE_".to_string()] } else { env_prefixes.clone() };
        let dir = env_dir.as_ref().map(|d| rathkit_pack::graph::absolute(&cwd, d)).unwrap_or_else(|| cwd.clone());
        let base = if public_path_given { options.public_path.as_str() } else { "/" };
        let env = rathkit_pack::env::EnvOptions { dir: &dir, mode: &mode, serve, ssr: options.server, prefixes: &prefixes, base, files: env_files };
        if let Some((defines, _)) = &mut worker_options {
            let env = rathkit_pack::env::EnvOptions { ssr: false, ..env.clone() };
            // (What is wrong with the files is said for the build itself.)
            if let Ok((definitions, _)) = rathkit_pack::env::definitions(&env, &|name| std::env::var(name).ok(), &defines.env_overrides()) {
                definitions.into_iter().for_each(|define| defines.add_default(define));
            }
        }
        match rathkit_pack::env::definitions(&env, &|name| std::env::var(name).ok(), &options.defines.env_overrides()) {
            Ok((definitions, read)) => {
                for define in definitions {
                    options.defines.add_default(define);
                }
                // A change to a .env file starts the build again (the values are in the output).
                restart_files.extend(read);
            }
            Err(message) => {
                eprintln!("error: {message}");
                return Done::Exit(ExitCode::FAILURE);
            }
        }
    }
    // As webpack and Vite: a package's `production` or `development` export follows the mode (not a --define). Naming either one with
    // --condition, or in a config file, takes the choice over.
    if !options.resolve.conditions.iter().any(|c| c == "production" || c == "development") {
        let development = mode == "development" || (serve && mode != "production");
        options.resolve.conditions.push(if development { "development" } else { "production" }.to_string());
    }
    // A program for a browser (the dev server, a page, `--platform-browser`) has no `process`: as in Vite, `process.env.NODE_ENV` is a constant
    // there (`NODE_ENV` of the environment if it is set), and a `--define` of it wins.
    if serve || !options.node_builtins || entries.iter().any(|e| e.to_ascii_lowercase().ends_with(".html")) {
        bundle_options.browser = true;
        // Only when a page loads the output: a program the dev server builds from a script entry may still run in Node.
        let page = !options.node_builtins || entries.iter().any(|e| e.to_ascii_lowercase().ends_with(".html"));
        options.empty_builtins = options.node_builtins && page;
        // As in Vite for a browser: the `browser` condition and field, and the `browser` map of a package (axios swaps its Node adapter for the browser one).
        if page {
            options.resolve.browser_map = true;
            if !options.resolve.conditions.iter().any(|c| c == "browser") {
                options.resolve.conditions.push("browser".to_string());
            }
            if options.resolve.main_fields == ["module", "main"] {
                options.resolve.main_fields.insert(0, "browser".to_string());
            }
        }
        let value = std::env::var("NODE_ENV").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| if serve { "development" } else { "production" }.to_string());
        if let Ok(define) = rathkit_pack::define::Define::parse("process.env.NODE_ENV", &format!("{value:?}")) {
            options.defines.add_default(define);
        }
    }
    // An html page names its entries: the module scripts it points at. They are built, and the page is written again pointing at the built files.
    let mut pages: Vec<Page> = Vec::new();
    // The development server reads its pages from the disk, each time one is asked for.
    let mut served_pages: Vec<ServedPage> = Vec::new();
    if serve {
        let mut expanded: Vec<String> = Vec::new();
        for entry in &entries {
            if !entry.to_ascii_lowercase().ends_with(".html") {
                expanded.push(entry.clone());
                continue;
            }
            let file = rathkit_pack::graph::absolute(&cwd, entry);
            let files = match page_files(&file, &cwd) {
                Ok(files) => files,
                Err(e) => {
                    eprintln!("error: {entry}: {e}");
                    return Done::Exit(ExitCode::FAILURE);
                }
            };
            if files.is_empty() {
                eprintln!("error: {entry} has no <script type=\"module\" src=\"...\"> to build");
                return Done::Exit(ExitCode::FAILURE);
            }
            for path in files.iter().map(|path| path.to_string_lossy().into_owned()) {
                if !expanded.contains(&path) {
                    expanded.push(path);
                }
            }
            served_pages.push(ServedPage { file, files: Some(files) });
        }
        // Several files on one page share their modules, as they do in a build of the page.
        if !served_pages.is_empty() && expanded.len() > 1 && !hmr && bundle_options.format == rathkit_pack::bundle::Format::Esm {
            bundle_options.splitting = true;
        }
        entries = expanded;
        // With scripts as entries, `/` is the project's own page if it has one.
        let own = cwd.join("index.html");
        if served_pages.is_empty() && own.is_file() {
            // (Read for telling later whether it has changed.)
            let _ = rathkit_pack::reads::read(&own);
            served_pages.push(ServedPage { file: own, files: None });
        }
    } else {
        let mut expanded = Vec::new();
        // The first script of a page has the name that the page was given, and with a Vite config that of the page itself, as Vite names it.
        let given = std::mem::take(&mut bundle_options.entry_bases);
        let of_page = plugin_host.as_ref().is_some_and(|h| h.info.builds_urls);
        let mut bases: Vec<Option<String>> = Vec::new();
        for (at, entry) in entries.iter().enumerate() {
            let base = given.get(at).cloned().flatten();
            if !entry.to_ascii_lowercase().ends_with(".html") {
                expanded.push(entry.clone());
                bases.push(base);
                continue;
            }
            let file = rathkit_pack::graph::absolute(&cwd, entry);
            let host = plugin_host.as_ref().filter(|h| !h.info.style_only);
            let read = match host {
                Some(host) => host.page(entry, file, &cwd),
                None => rathkit_pack::reads::read_to_string(&file).map(|html| (file, html)).map_err(|e| e.to_string()),
            };
            let (file, html) = match read {
                Ok(page) => page,
                Err(e) => {
                    eprintln!("error: {entry}: {e}");
                    return Done::Exit(ExitCode::FAILURE);
                }
            };
            let dir = file.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| cwd.clone());
            let mut by_plugin: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();
            let scripts: Vec<(rathkit_pack::html::ScriptRef, std::path::PathBuf)> = rathkit_pack::html::module_scripts(&html)
                .into_iter()
                .map(|s| {
                    let path = if let Some(rooted) = s.src.strip_prefix('/') { rathkit_pack::graph::absolute(&cwd, rooted) } else { rathkit_pack::graph::absolute(&dir, &s.src) };
                    if let Some(host) = host.filter(|_| !rathkit_pack::reads::is_file(&path)) {
                        // No file: a module of a plugin, perhaps. The build asks for it by the name the page has for it.
                        if let Ok(Some(found)) = host.resolve_id(&s.src, Some(&file.to_string_lossy()), false, "import-statement") {
                            let id = std::path::PathBuf::from(found.id);
                            by_plugin.insert(id.clone());
                            return (s, id);
                        }
                    }
                    (s, path)
                })
                .collect();
            let styles: Vec<(rathkit_pack::html::ScriptRef, std::path::PathBuf)> = rathkit_pack::html::style_sheets(&html)
                .into_iter()
                .map(|s| {
                    let path = if let Some(rooted) = s.src.strip_prefix('/') { rathkit_pack::graph::absolute(&cwd, rooted) } else { rathkit_pack::graph::absolute(&dir, &s.src) };
                    (s, path)
                })
                .filter(|(_, path)| rathkit_pack::reads::is_file(path))
                .collect();
            if scripts.is_empty() {
                eprintln!("error: {entry} has no <script type=\"module\" src=\"...\"> to build");
                return Done::Exit(ExitCode::FAILURE);
            }
            bases.push(base.or_else(|| std::path::Path::new(entry).file_stem().filter(|_| of_page).map(|stem| stem.to_string_lossy().into_owned())));
            expanded.extend(scripts.iter().chain(&styles).map(|(s, path)| if by_plugin.contains(path) { s.src.clone() } else { path.to_string_lossy().into_owned() }));
            bases.resize(expanded.len(), None);
            pages.push(Page { file, html, scripts, styles });
        }
        if bases.iter().any(Option::is_some) {
            bundle_options.entry_bases = bases;
        }
        if !pages.is_empty() && outdir.is_none() {
            eprintln!("error: a page is written next to its scripts; give --outdir");
            return Done::Exit(ExitCode::FAILURE);
        }
        entries = expanded;
        // Each script and sheet of a page is a file of its own (ES modules); the other formats make one file of them all.
        if !pages.is_empty() {
            match bundle_options.format {
                rathkit_pack::bundle::Format::Esm => bundle_options.splitting = true,
                rathkit_pack::bundle::Format::Iife => {}
                rathkit_pack::bundle::Format::Cjs => {
                    eprintln!("error: a page runs in a browser, which cannot load CommonJS; use --format esm (the default) or iife");
                    return Done::Exit(ExitCode::FAILURE);
                }
            }
        }
    }
    // Module federation: options from a file, or from a plugin in the config.
    let federation_json = match &federation_file {
        Some(file) => match rathkit_pack::reads::read_to_string(std::path::Path::new(file)).map_err(|e| e.to_string()).and_then(|t| rathkit_pack::json::Json::parse(&t).map_err(|e| e.to_string())) {
            Ok(json) => Some(json),
            Err(message) => {
                eprintln!("error: {file}: {message}");
                return Done::Exit(ExitCode::FAILURE);
            }
        },
        None => plugin_host.as_ref().and_then(|h| h.info.federation.clone()),
    };
    if let Some(json) = &federation_json {
        match rathkit_pack::federation::Federation::from_json(json, &cwd) {
            Ok(federation) => {
                let federation = std::sync::Arc::new(federation);
                if bundle_options.format != rathkit_pack::bundle::Format::Esm {
                    eprintln!("error: module federation needs the esm format");
                    return Done::Exit(ExitCode::FAILURE);
                }
                if outdir.is_none() && !serve {
                    eprintln!("error: module federation writes several files; give --outdir");
                    return Done::Exit(ExitCode::FAILURE);
                }
                bundle_options.splitting = true;
                bundle_options.federation = Some(federation.clone());
                options.federation = Some(federation);
            }
            Err(message) => {
                eprintln!("error: module federation: {message}");
                return Done::Exit(ExitCode::FAILURE);
            }
        }
    }
    // Minifying takes the comments out itself; text that is written as it was read leaves out the ones nobody reads.
    options.drop_comments = !(bundle_options.minify.whitespace || bundle_options.minify.identifiers || bundle_options.minify.syntax);
    if watch {
        // Watching builds again and again: modules whose files did not change are kept between builds.
        options.cache = Some(std::sync::Arc::new(rathkit_pack::graph::ModuleCache::default()));
        bundle_options.keep_scans = true;
        rathkit_pack::minify::keep_pieces(true);
    }
    let serve_state = if serve {
        // Maps are served from memory and name the files relative to the project.
        if bundle_options.sourcemap == rathkit_pack::bundle::SourceMapMode::None {
            bundle_options.sourcemap = rathkit_pack::bundle::SourceMapMode::Linked;
        }
        bundle_options.map_base = Some(cwd.clone());
        bundle_options.hot = true;
        // Copied files are at the top of the server and pages may be anywhere, so an address relative to the page would miss them. (The files of a remote
        // are for pages of other servers too.)
        if !public_path_given && matches!(options.public_path.as_str(), "" | "./") && options.federation.is_none() {
            options.public_path = "/".to_string();
        }
        Some(rathkit_pack::serve::ServeState::new(cwd.clone(), plugin_host.clone(), served_pages.iter().filter(|page| page.files.is_some()).map(|page| page.file.clone()).collect()))
    } else {
        None
    };
    // What `server` of a Vite config says, where the command line does not.
    let settings = plugin_host.as_ref().filter(|_| serve).map(|h| h.info.serve.clone()).unwrap_or_default();
    let next_ports = port.is_none() && settings.port.is_some() && !settings.strict_port;
    let port = port.or(settings.port).unwrap_or(5173);
    let host_name = host_name.or(settings.host).unwrap_or_else(|| "localhost".into());
    let open_page = open_page.or(settings.open).filter(|_| serve);
    if settings.https && !https {
        https = true;
        if let Some((cert, key)) = settings.https_files {
            (https_cert, https_key) = (Some(cert), Some(key));
        }
    }
    if let Some(state) = serve_state.as_ref().filter(|_| !settings.cors.is_empty() || !cors_origins.is_empty()) {
        state.allow_origins(settings.cors.iter().chain(&cors_origins).cloned().collect());
    }
    if https && serve_state.is_none() {
        eprintln!("error: --https is for rkp serve");
        return Done::Exit(ExitCode::from(2));
    }
    // Pages that a plugin makes for several entries each load the script of their own.
    if serve && entries.len() > 1 && bundle_options.format == rathkit_pack::bundle::Format::Esm && plugin_host.as_ref().is_some_and(|host| host.info.loads_sheets) {
        if hmr {
            eprintln!("warning: --hmr puts all entries in one script, and the pages of this config load one each: they are reloaded instead");
            hmr = false;
        }
        bundle_options.splitting = true;
    }
    if hmr {
        if serve_state.is_none() {
            eprintln!("error: --hmr is for rkp serve");
            return Done::Exit(ExitCode::from(2));
        }
        if options.federation.is_some() {
            eprintln!("error: --hmr does not work with module federation");
            return Done::Exit(ExitCode::from(2));
        }
        bundle_options.hmr = true;
        treeshake = false;
        options.skip_unasked = true;
        // React Fast Refresh needs the runtime of the project's own `react-refresh`, or the copy that Vite's plugins for React have in them.
        let runtime = ["react-refresh/cjs/react-refresh-runtime.development.js", "@vitejs/plugin-react/dist/refresh-runtime.js", "@vitejs/plugin-react-swc/refresh-runtime.js"]
            .iter()
            .find_map(|file| cwd.ancestors().map(|d| d.join("node_modules").join(file)).find(|f| f.is_file()));
        let has_react = cwd.ancestors().any(|d| d.join("node_modules").join("react").join("package.json").is_file());
        let wanted = react_refresh.unwrap_or(runtime.is_some() && has_react);
        if wanted {
            let Some(runtime) = runtime else {
                eprintln!("error: --react-refresh needs the react-refresh package (install it in the project)");
                return Done::Exit(ExitCode::from(2));
            };
            if let Some(state) = &serve_state {
                if let Err(e) = state.use_react_refresh(&runtime) {
                    eprintln!("error: cannot read {}: {e}", runtime.display());
                    return Done::Exit(ExitCode::from(2));
                }
            }
            bundle_options.react_refresh = true;
        } else if has_react && runtime.is_none() && react_refresh.is_none() && plugin_host.is_none() {
            eprintln!("note: an edit of a React component loads the page again; with the react-refresh package installed (pnpm add -D react-refresh) it is replaced and keeps its state");
        }
    }
    // (A page in development loads as fast with the whole file, and an edit is less work.)
    options.json_names = serve_state.is_none() && treeshake;
    if let (Some(state), Some(federation)) = (&serve_state, &options.federation) {
        // Declarations written after a rebuild are served as soon as they are there.
        let state = state.clone();
        federation.on_types(std::sync::Arc::new(move |files| state.add_files(files.iter().map(|f| (f.name.clone(), f.data.clone().unwrap_or_else(|| f.code.clone().into_bytes()))).collect())));
    }
    if let (Some(state), Some(_)) = (&serve_state, &options.federation) {
        // Pages of other dev servers load this one's files, and listen for its reloads.
        let mut origins = vec!["local".to_string()];
        origins.extend(settings.cors.iter().chain(&cors_origins).cloned());
        state.allow_origins(origins);
    }
    // Workers are scripts built on their own; the files they read and the files they copy are noted for the build that asked.
    // How a library of a webpack configuration gives out its exports (see `libraryAround` in compiler.mjs): the text before them and after them, or,
    // for CommonJS, a line at the end of the file.
    let around = std::env::var("RATHKIT_LIBRARY").ok().and_then(|text| rathkit_pack::json::Json::parse(&text).ok());
    let part = |name: &str| around.as_ref().and_then(|json| json.get(name)).and_then(|value| value.as_str()).map(str::to_string);
    bundle_options.entry_footer = part("footer");
    bundle_options.chunk_comments = around.is_some();
    if bundle_options.universal.is_some() && (bundle_options.splitting || bundle_options.preserve_modules) {
        eprintln!("error: --format umd and amd write one file: not with --splitting or --preserve-modules");
        return Done::Exit(ExitCode::from(2));
    }
    if bundle_options.format == rathkit_pack::bundle::Format::Iife && bundle_options.splitting {
        bundle_options.scripts = Some(rathkit_pack::bundle::Scripts {
            name: chunk_global.unwrap_or_else(|| "rkpChunks".to_string()),
            base: Some(options.public_path.clone()).filter(|path| path.starts_with('/') || path.contains("://")),
            apart: around.as_ref().is_some_and(|json| json.get("apart").is_some()),
            around: part("before").zip(part("after")),
        });
    }
    let workers = std::sync::Arc::new(WorkerLog::default());
    let (mut for_workers, mut worker_bundle) = (options.clone(), bundle_options.clone());
    worker_bundle.entry_footer = None;
    if let Some((defines, mut conditions)) = worker_options {
        conditions.extend(options.resolve.conditions.iter().filter(|c| *c == "production" || *c == "development").cloned());
        conditions.dedup();
        for_workers.defines = defines;
        for_workers.server = false;
        for_workers.node_builtins = false;
        for_workers.resolve.conditions = conditions;
        for_workers.resolve.browser_map = true;
        if for_workers.resolve.main_fields == ["module", "main"] {
            for_workers.resolve.main_fields.insert(0, "browser".to_string());
        }
        let value = std::env::var("NODE_ENV").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "production".to_string());
        if let Ok(define) = rathkit_pack::define::Define::parse("process.env.NODE_ENV", &format!("{value:?}")) {
            for_workers.defines.add_default(define);
        }
        worker_bundle.browser = true;
        worker_bundle.emit_assets = true;
        worker_bundle.opens_files = options.server;
    }
    if let Some(on) = plugin_host.as_ref().and_then(|h| h.info.worker_minify) {
        (worker_bundle.minify.whitespace, worker_bundle.minify.identifiers, worker_bundle.minify.syntax) = (on, on, on);
    }
    worker_bundle.one_sheet = false;
    // (The names of copied files get their extension by themselves.)
    options.minify_inline_css = bundle_options.css_minify.unwrap_or(bundle_options.minify.whitespace);
    // (For `rkp.transform('lightningcss', …)`: the addresses in a sheet are the caller's.)
    options.keep_css_urls = std::env::var_os("RATHKIT_CSS_PARTS").is_some();
    options.css_target = Some(bundle_options.css_target.unwrap_or(bundle_options.target));
    options.worker_names = plugin_host.as_ref().and_then(|h| h.info.worker_names.as_deref()).map(|names| names.strip_suffix(".js").unwrap_or(names).to_string());
    for_workers.worker_names = options.worker_names.clone();
    let worker_chunks = plugin_host.as_ref().and_then(|h| h.info.worker_chunks.clone()).map(|names| names.strip_suffix(".js").unwrap_or(&names).to_string());
    options.worker_builder = Some(worker_builder(cwd.clone(), for_workers, worker_bundle, worker_chunks, treeshake, workers.clone(), 0));
    if bundle_options.preserve_modules {
        if outdir.is_none() || outfile.is_some() || serve || !pages.is_empty() || options.federation.is_some() || bundle_options.format == rathkit_pack::bundle::Format::Iife {
            eprintln!("error: --preserve-modules writes a file for each module: give --outdir (not --outfile), and it is not for a page, serve, module federation or iife");
            return Done::Exit(ExitCode::from(2));
        }
        // The graph names modules by their real path (on Windows the long form, not 8.3 short names like RUNNER~1), so the root is the real path too.
        bundle_options.preserve_root = preserve_root.map(|r| {
            let absolute = std::path::absolute(&r).unwrap_or_else(|_| r.into());
            std::fs::canonicalize(&absolute).map(|c| rathkit_pack::resolve::without_verbatim_prefix(&c)).unwrap_or(absolute)
        });
    }
    if formats.len() > 1 {
        if watch || serve || !pages.is_empty() || options.federation.is_some() {
            eprintln!("error: a list of formats is for building a library once (not with watch, serve, a page or module federation)");
            return Done::Exit(ExitCode::from(2));
        }
        if outdir.is_none() && outfile.is_none() {
            eprintln!("error: several formats write several files; give --outdir or --outfile");
            return Done::Exit(ExitCode::from(2));
        }
        if bundle_options.out_extensions.iter().any(|(from, _)| from == ".js") {
            eprintln!("error: with several formats the files end in .mjs and .cjs; --out-extension:.js is for a single format");
            return Done::Exit(ExitCode::from(2));
        }
        if !exports_given {
            bundle_options.cjs_exports = rathkit_pack::bundle::CjsExports::Auto;
        }
    }
    if write_exports.is_some() && (outdir.is_none() || watch || serve) {
        eprintln!("error: --write-exports describes the files of a build written with --outdir (not watch or serve)");
        return Done::Exit(ExitCode::from(2));
    }
    let exports_target = write_exports.clone();
    if options.external.iter().any(|name| name.starts_with('.') || std::path::Path::new(name.as_str()).is_absolute()) {
        let folder = outdir.clone().map(std::path::PathBuf::from).or_else(|| outfile.as_ref().and_then(|file| std::path::Path::new(file).parent().map(std::path::Path::to_path_buf))).unwrap_or_default();
        let out_dir = std::env::var_os("RATHKIT_MAP_BASE").filter(|base| !base.is_empty()).map_or_else(|| rathkit_pack::resolve::normalize(&cwd.join(folder)), std::path::PathBuf::from);
        options.outside_files = rathkit_pack::graph::OutsideFiles::of(&options.external, &cwd, out_dir);
    }
    let job = std::sync::Arc::new(Job { allow_overwrite, cwd, entries, options, bundle_options, treeshake, outfile, outdir, host: plugin_host, config_file, watch, serve: serve_state, bind: (host_name, port), next_ports, open_page, restart_files, workers, pages, served_pages, metafile, list_files, depfile, ready_file, dts: dts.then(|| (dts_dir, tsconfig_path.clone(), dts_bundle)), https: https.then(|| (https_cert, https_key)), more_builds: exports_target.is_some() });
    if let Some(host) = &job.host {
        // Child compilers of webpack plugins build one entry as a script that sets a global.
        let for_children = job.clone();
        host.set_child_builder(Some(std::sync::Arc::new(move |entry: &str, global: &str| child_build(&for_children, entry, global))));
    }
    if job.watch {
        if std::env::var_os("RATHKIT_BUILD_WHEN_ASKED").is_some() {
            return build_when_asked(&job);
        }
        return watch_loop(job);
    }
    rathkit_pack::written::reset();
    let mut outcome = if formats.len() > 1 { run_formats(&job, &formats) } else { run_build(&job) };
    if let (true, Some(file)) = (outcome.ok, &exports_target) {
        match write_package_exports(&job, &formats, file) {
            Ok(summary) => println!("{summary}"),
            Err(message) => {
                eprintln!("error: --write-exports: {message}");
                outcome.ok = false;
            }
        }
    }
    if let Err(message) = finish_outputs(&job) {
        eprintln!("error: {message}");
        outcome.ok = false;
    }
    if let Some(host) = &job.host {
        if let Err(message) = host.close_bundle() {
            eprintln!("error: {message}");
        }
        host.shutdown();
    }
    Done::Exit(if outcome.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// Everything one build needs, fixed once the command line and the config are read.
struct Job {
    allow_overwrite: bool,
    cwd: std::path::PathBuf,
    entries: Vec<String>,
    options: rathkit_pack::graph::GraphOptions,
    bundle_options: rathkit_pack::bundle::Options,
    treeshake: bool,
    outfile: Option<String>,
    outdir: Option<String>,
    host: Option<std::sync::Arc<rathkit_pack::plugins::PluginHost>>,
    config_file: Option<String>,
    watch: bool,
    serve: Option<std::sync::Arc<rathkit_pack::serve::ServeState>>,
    bind: (String, u16),
    /// The port is the config's, and the next free one will do.
    next_ports: bool,
    /// `--open`: the address on the server to open in a browser.
    open_page: Option<String>,
    /// Files read at startup whose change means starting again (`tsconfig.json`).
    restart_files: Vec<std::path::PathBuf>,
    workers: std::sync::Arc<WorkerLog>,
    pages: Vec<Page>,
    served_pages: Vec<ServedPage>,
    /// Where to write what went into the build and what came out, as JSON.
    metafile: Option<String>,
    /// Where to write the list of the files the build wrote, one path to a line.
    list_files: Option<String>,
    /// `--ready-file`: where to say that the first build is done and the server (or the watcher) is up.
    ready_file: Option<String>,
    /// Where to write the list of the files the build looked at.
    depfile: Option<String>,
    /// `--dts`: with the folder to write the declarations to, or none for the output folder.
    dts: Option<(Option<String>, Option<String>, bool)>,
    /// `--https`: the certificate and key files, or none for a self-signed certificate.
    https: Option<(Option<String>, Option<String>)>,
    /// Another build follows this one (a library in several formats), so the process must not end with it.
    more_builds: bool,
}

/// `--write-exports`: puts what the build wrote into a `package.json`: `main`, `module`, `types` and the `exports` map, with a subpath
/// for each entry (`.` for `index`, or for the only entry). Other fields are kept; the file is written with two-space indentation.
fn write_package_exports(job: &Job, formats: &[rathkit_pack::bundle::Format], file: &str) -> Result<String, String> {
    use rathkit_pack::bundle::Format;
    use rathkit_pack::json::Json;
    let outdir = job.outdir.as_ref().ok_or("it needs --outdir")?;
    let target = job.cwd.join(file);
    let package_dir = target.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| job.cwd.clone());
    // A file that does not exist yet starts as a copy of the project's own `package.json`, which is left as it is.
    let text = match std::fs::read_to_string(&target) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let source = job.cwd.join("package.json");
            std::fs::read_to_string(&source).map_err(|_| format!("{}: {e} (and there is no package.json in {} to start it from)", target.display(), job.cwd.display()))?
        }
        Err(e) => return Err(format!("{}: {e}", target.display())),
    };
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Json::Object(mut fields) = Json::parse_jsonc(&text).map_err(|e| format!("{}: {} (at {})", target.display(), e.message, e.pos))? else {
        return Err(format!("{} is not a JSON object", target.display()));
    };
    let outdir_abs = job.cwd.join(outdir);
    // From the package folder, as `./dist/index.mjs`.
    let from_package = |path: &std::path::Path| -> String {
        let relative = rathkit_pack::sourcemap::relative(&package_dir, path);
        let relative = relative.replace('\\', "/");
        if relative.starts_with("../") || relative.starts_with("./") { relative } else { format!("./{relative}") }
    };
    let entries: Vec<std::path::PathBuf> = job.entries.iter().map(|e| job.cwd.join(e)).collect();
    let entries: Vec<std::path::PathBuf> = if job.bundle_options.preserve_modules { entries.into_iter().map(|e| std::fs::canonicalize(&e).map(|c| rathkit_pack::resolve::without_verbatim_prefix(&c)).unwrap_or(e)).collect() } else { entries };
    // Where each entry's file is, from the output folder: a folder of its own sources with --preserve-modules, the file name otherwise.
    let base: std::path::PathBuf = match &job.bundle_options.preserve_root {
        Some(root) => root.clone(),
        None => entries
            .iter()
            .filter_map(|e| e.parent().map(|p| p.to_path_buf()))
            .reduce(|a, b| a.components().zip(b.components()).take_while(|(x, y)| x == y).map(|(x, _)| x).collect())
            .unwrap_or_default(),
    };
    let names: Vec<String> = entries
        .iter()
        .map(|e| {
            let stem = e.with_extension("");
            if job.bundle_options.preserve_modules {
                stem.strip_prefix(&base).unwrap_or(&stem).to_string_lossy().replace('\\', "/")
            } else {
                stem.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            }
        })
        .collect();
    let types_dir = match &job.dts {
        Some((Some(dir), _, _)) => Some(job.cwd.join(dir)),
        Some(_) => Some(outdir_abs.clone()),
        None => None,
    };
    let string = |s: String| Json::String(s);
    let mut map: Vec<(String, Json)> = Vec::new();
    let (mut main, mut module, mut types) = (None, None, None);
    for (position, name) in names.iter().enumerate() {
        let subpath = if name == "index" || names.len() == 1 { ".".to_string() } else { format!("./{name}") };
        let mut conditions: Vec<(String, Json)> = Vec::new();
        let flat = job.bundle_options.preserve_modules || names.len() > 1;
        let _ = flat;
        let file = |extension: &str| outdir_abs.join(format!("{name}{extension}"));
        let dts = types_dir.as_ref().map(|d| d.join(format!("{name}.d.ts"))).filter(|f| f.is_file());
        if let Some(dts) = &dts {
            conditions.push(("types".into(), string(from_package(dts))));
        }
        let several = formats.len() > 1;
        for &format in formats {
            let extension = match (format, several) {
                (Format::Cjs, true) => ".cjs",
                (_, true) => ".mjs",
                _ => ".js",
            };
            let path = file(extension);
            if !path.is_file() {
                return Err(format!("{} was not written, so the exports cannot name it (the exports name the files after their entries: with one entry and one format use --entry-names=[name] or --splitting)", path.display()));
            }
            let value = string(from_package(&path));
            match format {
                Format::Esm => conditions.push(("import".into(), value)),
                Format::Cjs => conditions.push(("require".into(), value)),
                Format::Iife => conditions.push(("default".into(), value)),
            }
            if subpath == "." || position == 0 && names.len() > 1 && !names.iter().any(|n| n == "index") {
                match format {
                    Format::Cjs => main = Some(from_package(&path)),
                    Format::Esm => module = Some(from_package(&path)),
                    Format::Iife => main = Some(from_package(&path)),
                }
            }
        }
        if subpath == "." {
            types = dts.as_ref().map(|d| from_package(d));
        }
        // A package with one format has a `default` for what the other conditions miss.
        let fallback = conditions.iter().rev().find(|(k, _)| k != "types").map(|(_, v)| v.clone());
        if let (Some(value), false) = (fallback, several) {
            if !conditions.iter().any(|(k, _)| k == "default") {
                conditions.push(("default".into(), value));
            }
        }
        map.push((subpath, Json::Object(conditions)));
    }
    map.sort_by_key(|(k, _)| k != ".");
    map.push(("./package.json".into(), string("./package.json".into())));
    if main.is_none() {
        main = module.clone();
    }
    let mut set = |key: &str, value: Option<Json>| {
        let Some(value) = value else { return };
        match fields.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => fields.push((key.to_string(), value)),
        }
    };
    set("main", main.map(Json::String));
    set("module", module.map(Json::String));
    set("types", types.map(Json::String));
    set("exports", Some(Json::Object(map.clone())));
    let mut out = String::new();
    pretty_json(&Json::Object(fields), 0, &mut out);
    out.push('\n');
    std::fs::write(&target, &out).map_err(|e| format!("{}: {e}", target.display()))?;
    rathkit_pack::written::record(&target, rathkit_pack::written::Kind::Exports, out.len() as u64);
    Ok(format!("{}  exports for {} entr{}", target.display(), names.len(), if names.len() == 1 { "y" } else { "ies" }))
}

/// JSON with two-space indentation, as `package.json` is written.
fn pretty_json(value: &rathkit_pack::json::Json, depth: usize, out: &mut String) {
    use rathkit_pack::json::Json;
    let pad = "  ".repeat(depth + 1);
    match value {
        Json::Array(items) if !items.is_empty() => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                out.push_str(&pad);
                pretty_json(item, depth + 1, out);
                out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push(']');
        }
        Json::Object(entries) if !entries.is_empty() => {
            out.push_str("{\n");
            for (i, (key, item)) in entries.iter().enumerate() {
                out.push_str(&pad);
                out.push_str(&Json::String(key.clone()).to_string());
                out.push_str(": ");
                pretty_json(item, depth + 1, out);
                out.push_str(if i + 1 < entries.len() { ",\n" } else { "\n" });
            }
            out.push_str(&"  ".repeat(depth));
            out.push('}');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// The metafile a build described, and whether it wrote files (see `rathkit_pack::metafile`), until the whole command is over.
static DESCRIBED: std::sync::Mutex<Option<(rathkit_pack::json::Json, bool)>> = std::sync::Mutex::new(None);

/// When a command is over: writes the metafile, which lists the files that were written, and `--list-files`. Neither of the two lists itself.
fn finish_outputs(job: &Job) -> Result<(), String> {
    let write = |file: &str, text: String| -> Result<(), String> {
        let target = std::path::absolute(file).unwrap_or_else(|_| job.cwd.join(file));
        target.parent().filter(|p| !p.as_os_str().is_empty()).map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&target, &text)).map_err(|e| format!("{file}: {e}"))?;
        rathkit_pack::written::record(&target, rathkit_pack::written::Kind::Metafile, text.len() as u64);
        Ok(())
    };
    // The depfile first: it is a file the build wrote, so the list of the written files has it.
    write_depfile(job)?;
    let described = DESCRIBED.lock().unwrap().take();
    if let (Some(file), Some((json, listed))) = (&job.metafile, described) {
        let text = rathkit_pack::metafile::finish(json, &rathkit_pack::written::all(), &job.cwd, listed);
        write(file, text)?;
    }
    if let Some(file) = &job.list_files {
        let mut text = String::new();
        for w in rathkit_pack::written::all() {
            text.push_str(&w.path.to_string_lossy());
            text.push('\n');
        }
        std::fs::write(std::path::absolute(file).unwrap_or_else(|_| job.cwd.join(file)), text).map_err(|e| format!("{file}: {e}"))?;
    }
    Ok(())
}

/// One build whose files are listed from the start: for the builds of a watching run, one after the other.
fn run_tracked(job: &Job) -> Outcome {
    rathkit_pack::written::reset();
    let mut outcome = run_build(job);
    if let Err(message) = finish_outputs(job) {
        eprintln!("error: {message}");
        outcome.ok = false;
    }
    outcome
}

/// `--depfile`: what the build looked at, as JSON with the paths from the working folder (`..` where needed, `/` between the parts), so the
/// same build in two checkouts of one layout writes the same file: `{"read":[...],"missing":[...]}`. A path ending in `/` is a folder.
fn write_depfile(job: &Job) -> Result<(), String> {
    let Some(file) = &job.depfile else { return Ok(()) };
    let (read, missing) = rathkit_pack::reads::all();
    let from_process = std::env::current_dir().ok();
    let shown = |path: &std::path::Path| -> String {
        let folder = path.to_string_lossy().ends_with('/');
        let mut parts: Vec<std::path::Component> = Vec::new();
        for part in path.components() {
            match part {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir if matches!(parts.last(), Some(std::path::Component::Normal(_))) => {
                    parts.pop();
                }
                other => parts.push(other),
            }
        }
        let path: std::path::PathBuf = parts.iter().collect();
        let inside = [Some(&job.cwd), from_process.as_ref()].into_iter().flatten().find_map(|base| path.strip_prefix(base).ok().map(|p| p.to_string_lossy().replace('\\', "/")));
        let mut text = match inside {
            Some(text) => text,
            None if path.components().next() == job.cwd.components().next() => rathkit_pack::sourcemap::relative(&job.cwd, &path),
            None => path.to_string_lossy().replace('\\', "/"),
        };
        if folder && !text.ends_with('/') {
            text.push('/');
        }
        text
    };
    let list = |paths: Vec<std::path::PathBuf>| {
        let mut names: Vec<String> = paths.iter().map(|p| shown(p)).collect();
        names.sort();
        names.dedup();
        rathkit_pack::json::Json::Array(names.into_iter().map(rathkit_pack::json::Json::String).collect())
    };
    let mut text = rathkit_pack::json::Json::Object(vec![("read".to_string(), list(read)), ("missing".to_string(), list(missing))]).to_string();
    text.push('\n');
    let target = std::path::absolute(file).unwrap_or_else(|_| job.cwd.join(file));
    target.parent().filter(|p| !p.as_os_str().is_empty()).map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&target, &text)).map_err(|e| format!("{file}: {e}"))?;
    rathkit_pack::written::record(&target, rathkit_pack::written::Kind::Metafile, text.len() as u64);
    Ok(())
}

/// A library written in several formats: one build for each, the ES module files ending in `.mjs` and the CommonJS ones in `.cjs`.
/// The declarations and the metafile are written once.
fn run_formats(job: &Job, formats: &[rathkit_pack::bundle::Format]) -> Outcome {
    use rathkit_pack::bundle::Format;
    let mut outcome = Outcome { ok: true, watched: Vec::new(), optional: Vec::new(), error: None, rewritten: Vec::new() };
    // ES modules are split when there are several entries, so what they share is written once. CommonJS cannot be split: each entry is
    // built on its own then, and carries what it needs.
    let mut plan: Vec<(Format, Vec<String>)> = Vec::new();
    for &format in formats {
        if format == Format::Cjs && job.entries.len() > 1 && !job.bundle_options.preserve_modules {
            plan.extend(job.entries.iter().map(|e| (format, vec![e.clone()])));
        } else {
            plan.push((format, job.entries.clone()));
        }
    }
    plan.sort_by_key(|(format, _)| *format == Format::Cjs);
    let total = plan.len();
    for (position, (format, entries)) in plan.into_iter().enumerate() {
        let extension = if format == Format::Cjs { ".cjs" } else { ".mjs" };
        let mut bundle_options = job.bundle_options.clone();
        bundle_options.format = format;
        bundle_options.splitting = format == Format::Esm && entries.len() > 1;
        bundle_options.out_extensions.push((".js".to_string(), extension.to_string()));
        // One entry is one file, named after the entry's file (or by --entry-names, which names it the same way).
        if let ([entry], None, None) = (entries.as_slice(), &job.outfile, &job.bundle_options.entry_template) {
            if let Some(stem) = std::path::Path::new(entry).file_stem() {
                bundle_options.file_name = Some(format!("{}.js", stem.to_string_lossy()));
            }
        }
        let run = Job {
            next_ports: false,
            open_page: None,
            allow_overwrite: job.allow_overwrite,
            cwd: job.cwd.clone(),
            entries,
            options: job.options.clone(),
            bundle_options,
            treeshake: job.treeshake,
            outfile: job.outfile.as_ref().map(|f| std::path::Path::new(f).with_extension(&extension[1..]).to_string_lossy().into_owned()),
            outdir: job.outdir.clone(),
            host: job.host.clone(),
            config_file: job.config_file.clone(),
            watch: false,
            serve: None,
            bind: job.bind.clone(),
            restart_files: job.restart_files.clone(),
            workers: job.workers.clone(),
            pages: Vec::new(),
            served_pages: Vec::new(),
            metafile: if position == 0 { job.metafile.clone() } else { None },
            list_files: None,
            ready_file: None,
            depfile: None,
            dts: if position == 0 { job.dts.clone() } else { None },
            https: None,
            more_builds: job.more_builds || position + 1 < total,
        };
        let one = run_build(&run);
        outcome.ok &= one.ok;
        outcome.watched.extend(one.watched);
        outcome.optional.extend(one.optional);
        outcome.rewritten.extend(one.rewritten);
        if one.error.is_some() {
            outcome.error = one.error;
        }
        if !one.ok {
            break;
        }
    }
    outcome
}

/// An html page given as an entry: its text, and the scripts in it with the files they come from.
/// A page of the development server, and the scripts and style sheets it named when the build began (if they are what is built).
struct ServedPage {
    file: std::path::PathBuf,
    files: Option<Vec<std::path::PathBuf>>,
}

/// The module scripts and style sheets of a page that are files of the project.
fn page_files(page: &std::path::Path, cwd: &std::path::Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let html = rathkit_pack::reads::read_to_string(page)?;
    let dir = page.parent().unwrap_or(cwd);
    let scripts = rathkit_pack::html::module_scripts(&html);
    if scripts.is_empty() {
        return Ok(Vec::new());
    }
    let sheets = rathkit_pack::html::style_sheets(&html).into_iter().map(|s| rathkit_pack::html::target(&s.src, dir, cwd)).filter(|path| path.is_file());
    Ok(scripts.iter().map(|s| rathkit_pack::html::target(&s.src, dir, cwd)).chain(sheets).collect())
}

struct Page {
    file: std::path::PathBuf,
    html: String,
    scripts: Vec<(rathkit_pack::html::ScriptRef, std::path::PathBuf)>,
    /// The style sheets it links: they are built too, and the link points at the built sheet.
    styles: Vec<(rathkit_pack::html::ScriptRef, std::path::PathBuf)>,
}

/// The pages of a build, written next to its scripts: each script points at the built file, the style sheets are linked,
/// the images and other files a page names are copied, plugins' `transformIndexHtml` runs with the built files, and
/// `public/` is copied.
fn write_pages(job: &Job, dir: &std::path::Path, output: &rathkit_pack::bundle::Output) -> Result<(), String> {
    if job.pages.is_empty() {
        return Ok(());
    }
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).map(|c| rathkit_pack::resolve::without_verbatim_prefix(&c)).unwrap_or_else(|_| p.to_path_buf());
    // Style sheet files end in `.css`, or in what --out-extension:.css= says.
    let css_extension = job.bundle_options.out_extensions.iter().find(|(from, _)| from == ".css").map_or(".css", |(_, to)| to.as_str());
    let sheets: Vec<&str> = output.files.iter().map(|f| f.name.as_str()).filter(|n| n.ends_with(css_extension)).collect();
    let public = job.cwd.join("public");
    // A page is written at its place under the folder that holds all the pages, so `index.html` and `nested/index.html` stay two files.
    // (Those of an app, under the folder of the project, as in Vite.)
    let of_app = std::env::var_os("RATHKIT_BUILD_HOST").is_some() && std::env::var_os("RATHKIT_PLACE_OF").is_none_or(|tool| tool != "bun");
    let root = pages_root(&job.pages).filter(|_| !of_app || job.pages.iter().any(|p| !p.file.starts_with(&job.cwd))).unwrap_or_else(|| job.cwd.clone());
    for page in &job.pages {
        let mut html = page.html.clone();
        let under = page.file.strip_prefix(&root).ok().and_then(|p| p.parent()).map(|p| p.to_path_buf()).unwrap_or_default();
        // The files are written in `dir`: a page in a folder below it reaches them one folder up for each folder, unless the public path is absolute.
        let public_path = if job.options.public_path.starts_with('/') || job.options.public_path.contains("://") {
            job.options.public_path.clone()
        } else {
            let up = "../".repeat(under.components().count());
            let path = job.options.public_path.as_str();
            format!("{up}{}", if up.is_empty() { path } else { path.trim_start_matches("./") })
        };
        // Every change to the text, with the place it is made at; applied last first so the places of the others stay true.
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        // With ES modules each script and sheet is a file of its own. In the other formats everything is one file, which the
        // first script loads and the first sheet links; the other tags would load it again, so they go.
        let single = !job.bundle_options.splitting;
        let mut refs: Vec<(&rathkit_pack::html::ScriptRef, &std::path::PathBuf, bool)> = page.scripts.iter().map(|(s, p)| (s, p, false)).chain(page.styles.iter().map(|(s, p)| (s, p, true))).collect();
        refs.sort_by_key(|(r, _, _)| r.start);
        let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (reference, path, is_sheet) in refs {
            let built = output.chunks.iter().find(|c| c.is_entry && (single || c.facade_module.as_ref().is_some_and(|m| canon(std::path::Path::new(m)) == canon(path))));
            let Some(chunk) = built else { return Err(format!("{}: no built file for {}", page.file.display(), reference.src)) };
            let file = if is_sheet {
                // A sheet is built as an entry: its rules are in the `.css` beside the (empty) script.
                let sheet_of = |file: &str| output.chunks.iter().find(|c| c.file == file).and_then(|c| c.css.clone()).unwrap_or_default();
                let mut sheet = sheet_of(&chunk.file);
                if !output.files.iter().any(|f| f.name == sheet) {
                    // A script of the page imports the same sheet, so its rules are in a chunk that both load: the sheet of the first
                    // chunk the stand-in imports that has one (the others are linked at the end of the head, as every sheet that is not named).
                    let mut seen = vec![chunk.file.clone()];
                    let mut at = 0;
                    let mut found = None;
                    while at < seen.len() && found.is_none() {
                        if let Some(info) = output.chunks.iter().find(|c| c.file == seen[at]) {
                            for name in &info.imports {
                                if !seen.contains(name) && output.chunks.iter().any(|c| c.file == *name) {
                                    seen.push(name.clone());
                                    let own = sheet_of(name);
                                    if found.is_none() && output.files.iter().any(|f| f.name == own) {
                                        found = Some(own);
                                    }
                                }
                            }
                        }
                        at += 1;
                    }
                    sheet = found.ok_or_else(|| format!("{}: no built style sheet for {}", page.file.display(), reference.src))?;
                }
                sheet
            } else {
                chunk.file.clone()
            };
            if used.insert(file.clone()) {
                edits.push((reference.start, reference.end, format!("{}{}", public_path, file)));
            } else {
                edits.push((reference.tag_start, reference.tag_end, String::new()));
            }
        }
        // Images, icons, media and the `url()`s of `<style>` blocks: files of the project are copied under a name with a hash.
        // A file that is in `public/` stays where it is, and one that is nowhere stays as written.
        let page_dir = page.file.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| job.cwd.clone());
        for reference in rathkit_pack::html::assets(&page.html) {
            let (wanted, suffix) = match reference.src.find(['?', '#']) {
                Some(at) => (&reference.src[..at], &reference.src[at..]),
                None => (reference.src.as_str(), ""),
            };
            let file = match wanted.strip_prefix('/') {
                Some(rooted) if rathkit_pack::reads::is_file(&public.join(rooted)) => continue,
                Some(rooted) => job.cwd.join(rooted),
                None => page_dir.join(wanted),
            };
            if !rathkit_pack::reads::is_file(&file) {
                continue;
            }
            let bytes = rathkit_pack::reads::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let name = rathkit_pack::loader::asset_name(&job.options.asset_names, &file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), &bytes);
            std::fs::write(dir.join(&name), &bytes).map_err(|e| format!("{name}: {e}"))?;
            rathkit_pack::written::record(&dir.join(&name), rathkit_pack::written::Kind::Asset, bytes.len() as u64);
            edits.push((reference.start, reference.end, format!("{}{name}{suffix}", public_path)));
        }
        edits.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
        for (start, end, text) in edits {
            html.replace_range(start..end, &text);
        }
        let links: String = sheets.iter().filter(|n| !mentions_file(&html, n)).map(|n| format!("<link rel=\"stylesheet\" href=\"{}{n}\">\n", public_path)).collect();
        if !links.is_empty() {
            match html.to_ascii_lowercase().find("</head>") {
                Some(at) => html.insert_str(at, &links),
                None => html = format!("{links}{html}"),
            }
        }
        let relative = page.file.strip_prefix(&job.cwd).unwrap_or(&page.file).to_path_buf();
        if let Some(host) = &job.host {
            html = host.transform_built_page(&html, &format!("/{}", relative.to_string_lossy().replace('\\', "/")))?;
        }
        let target = dir.join(&under).join(relative.file_name().map(std::path::PathBuf::from).unwrap_or_default());
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&target, &html).map_err(|e| format!("{}: {e}", target.display()))?;
        rathkit_pack::written::record(&target, rathkit_pack::written::Kind::Html, html.len() as u64);
        println!("{}  page", target.display());
    }
    // (Of an app, the files of its public folder are there already, or not wanted: see `buildEnvironment` in app.mjs.)
    if of_app { Ok(()) } else { copy_public(&public, dir) }
}

/// The folder that holds every page: pages are written under their place in it.
fn pages_root(pages: &[Page]) -> Option<std::path::PathBuf> {
    let mut root: Option<std::path::PathBuf> = None;
    for page in pages {
        let dir = page.file.parent()?;
        root = Some(match root {
            None => dir.to_path_buf(),
            Some(r) => r.components().zip(dir.components()).take_while(|(a, b)| a == b).map(|(a, _)| a).collect(),
        });
    }
    root
}

/// Whether `html` names the file `name` as a whole: the name is not the end of a longer file name (`m.css` is not in `chunk-qm.css`).
fn mentions_file(html: &str, name: &str) -> bool {
    let name_char = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
    html.match_indices(name).any(|(at, _)| !html[..at].chars().next_back().is_some_and(name_char) && !html[at + name.len()..].chars().next().is_some_and(name_char))
}

/// What is in `public/` goes to the output as it is.
fn copy_public(from: &std::path::Path, to: &std::path::Path) -> Result<(), String> {
    if !rathkit_pack::reads::is_dir(from) {
        return Ok(());
    }
    for entry in std::fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            copy_public(&entry.path(), &target)?;
        } else {
            rathkit_pack::reads::note(&entry.path(), true);
            let bytes = std::fs::copy(entry.path(), &target).map_err(|e| format!("{}: {e}", target.display()))?;
            rathkit_pack::written::record(&target, rathkit_pack::written::Kind::Public, bytes);
        }
    }
    Ok(())
}

/// What building workers read and wrote, kept for the build that asked for them.
#[derive(Default)]
struct WorkerLog {
    watched: std::sync::Mutex<Vec<std::path::PathBuf>>,
    /// Files the workers copy (images they import): name and bytes.
    files: std::sync::Mutex<Vec<(String, Vec<u8>)>>,
}

/// Builds a script on its own as an ES module with the options of the main build: what a worker is made of.
/// A worker that starts workers is built the same way, a few levels deep.
fn worker_builder(cwd: std::path::PathBuf, options: rathkit_pack::graph::GraphOptions, bundle_options: rathkit_pack::bundle::Options, chunks: Option<String>, treeshake: bool, log: std::sync::Arc<WorkerLog>, depth: usize) -> std::sync::Arc<rathkit_pack::graph::WorkerBuilder> {
    std::sync::Arc::new(move |entry: &std::path::Path, alone: bool| {
        let mut inner = options.clone();
        inner.cache = None;
        inner.skip_unasked = false;
        inner.federation = None;
        inner.worker_builder = (depth < 3).then(|| worker_builder(cwd.clone(), options.clone(), bundle_options.clone(), chunks.clone(), treeshake, log.clone(), depth + 1));
        let graph = rathkit_pack::graph::build(&cwd, &[entry.to_string_lossy().into_owned()], &inner);
        log.watched.lock().unwrap().extend(graph.modules.iter().map(|m| m.path.clone()).filter(|p| p.is_file()));
        if graph.has_errors() {
            return Err(graph.diagnostics.iter().filter(|d| d.severity == rathkit_pack::graph::Severity::Error).map(|d| d.message.clone()).collect::<Vec<_>>().join("\n"));
        }
        let linked = rathkit_pack::link::link(&graph);
        let shaken = if treeshake { rathkit_pack::shake::shake(&graph, &linked) } else { rathkit_pack::shake::keep_everything(&graph) };
        let mut o = bundle_options.clone();
        // Where the page has plain scripts a worker is started as one: a script by itself, which works as a module too.
        let script = o.scripts.take().is_some();
        o.format = if script { rathkit_pack::bundle::Format::Iife } else { rathkit_pack::bundle::Format::Esm };
        o.global_name = None;
        o.splitting = false;
        o.sourcemap = rathkit_pack::bundle::SourceMapMode::None;
        o.entry_names = Vec::new();
        // The script is a file of the folder its name says, and names the files it copies from there.
        let names = options.worker_names.as_deref().unwrap_or(&options.asset_names);
        o.file_name = names.rsplit_once('/').map(|(folder, _)| format!("{folder}/worker.js"));
        (o.entry_template, o.chunk_template, o.first_template, o.namer) = (None, None, None, None);
        o.globals = Vec::new();
        o.federation = None;
        o.hot = false;
        o.hmr = false;
        o.react_refresh = false;
        o.map_base = None;
        // What the worker loads with `import()` can be files of its own. No file imports from the worker's script, whose name is not known yet:
        // what both need is a file as well.
        let loads = graph.modules.iter().any(|m| m.record.requests.iter().any(|r| r.kind == rathkit_pack::module::RequestKind::Dynamic));
        if let Some(names) = chunks.as_ref().filter(|_| !alone && loads && !script) {
            let mut o = o.clone();
            o.splitting = true;
            o.entry_names = vec![Some(o.file_name.take().unwrap_or_else(|| "worker.js".to_string()))];
            o.chunk_template = Some(names.clone());
            o.whole_names = false;
            let output = rathkit_pack::bundle::bundle(&graph, &linked, &shaken, &o).map_err(|d| d.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("\n"))?;
            // (A style sheet is loaded into a page, which a worker has not: such a worker stays one file.)
            if !output.files.iter().any(|f| f.name.ends_with(".css")) {
                let mut files = output.files.into_iter();
                let script = files.next().map(|f| f.code).unwrap_or_default();
                log.files.lock().unwrap().extend(files.map(|f| (f.name, f.data.unwrap_or_else(|| f.code.into_bytes()))));
                return Ok(script.into_bytes());
            }
        }
        match rathkit_pack::bundle::bundle(&graph, &linked, &shaken, &o) {
            Ok(output) => {
                log.files.lock().unwrap().extend(output.files.iter().skip(1).filter_map(|f| f.data.as_ref().map(|d| (f.name.clone(), d.clone()))));
                Ok(output.into_code().into_bytes())
            }
            Err(diagnostics) => Err(diagnostics.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("\n")),
        }
    })
}

struct Outcome {
    ok: bool,
    /// Files whose change should start another build.
    watched: Vec<std::path::PathBuf>,
    /// Those of them that may not be there.
    optional: Vec<std::path::PathBuf>,
    /// What went wrong, for the page.
    error: Option<String>,
    /// The output files that were there before the build wrote them: writing one again changes no folder's list of files.
    rewritten: Vec<std::path::PathBuf>,
}

/// How a run of the command ended: with an exit code, or by asking to be started again (the
/// config file changed while watching).
enum Done {
    Exit(ExitCode),
    Restart,
}

fn format_name(format: rathkit_pack::bundle::Format) -> &'static str {
    match format {
        rathkit_pack::bundle::Format::Esm => "es",
        rathkit_pack::bundle::Format::Cjs => "cjs",
        rathkit_pack::bundle::Format::Iife => "iife",
    }
}

/// One entry built alone as a CommonJS module: what a webpack child compiler returns.
fn child_build(job: &Job, entry: &str, _global: &str) -> Result<(String, Vec<(String, Vec<u8>)>), String> {
    let graph = rathkit_pack::graph::build(&job.cwd, &[entry.to_string()], &job.options);
    if graph.has_errors() {
        return Err(graph.diagnostics.iter().filter(|d| d.severity == rathkit_pack::graph::Severity::Error).map(|d| d.message.clone()).collect::<Vec<_>>().join("\n"));
    }
    let linked = rathkit_pack::link::link(&graph);
    let shaken = rathkit_pack::shake::shake(&graph, &linked);
    let mut options = job.bundle_options.clone();
    // CommonJS keeps `require` for what stays outside; the caller wraps the result in the global it wants.
    options.format = rathkit_pack::bundle::Format::Cjs;
    options.global_name = None;
    options.splitting = false;
    options.sourcemap = rathkit_pack::bundle::SourceMapMode::None;
    options.minify = Default::default();
    options.entry_names = Vec::new();
    (options.preserve_modules, options.preserve_root, options.preserve_entries) = (false, None, 0);
    options.file_name = None;
    // (The entry can have a made-up name, which is not one for a template.)
    (options.entry_template, options.chunk_template, options.first_template, options.namer) = (None, None, None, None);
    options.globals = Vec::new();
    match rathkit_pack::bundle::bundle(&graph, &linked, &shaken, &options) {
        Ok(output) => {
            let assets = output.files.iter().filter_map(|f| f.data.as_ref().map(|d| (f.name.clone(), d.clone()))).collect();
            Ok((output.into_code(), assets))
        }
        Err(diagnostics) => Err(diagnostics.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("\n")),
    }
}

/// Whether a configuration file is webpack's or Rspack's (`webpack.config.js`, `rspack.config.ts`, ...).
fn is_webpack_config(file: &str) -> bool {
    let name = std::path::Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    name.starts_with("webpack.config.") || name.starts_with("rspack.config.")
}

/// One build: plugins' `buildStart`, the graph, link, shake, bundle, the output hooks, and
/// writing the files.
fn run_build(job: &Job) -> Outcome {
    let patched_before = rathkit_pack::graph::PATCHED_BUILDS.load(std::sync::atomic::Ordering::Relaxed);
    use rathkit_pack::graph::{Severity, build};
    let cwd = &job.cwd;
    let options = &job.options;
    let (outfile, outdir) = (&job.outfile, &job.outdir);
    let plugin_host = &job.host;
    let mut bundle_options = job.bundle_options.clone();
    let mut outcome = Outcome { ok: false, watched: Vec::new(), optional: Vec::new(), error: None, rewritten: Vec::new() };
    if let Some(host) = plugin_host {
        if let Err(message) = host.build_start() {
            eprintln!("error: {message}");
            return outcome;
        }
    }
    let timing = std::env::var_os("RATHKIT_TIMING").is_some();
    let started = Instant::now();
    // Plugins may ask for more entry points (`this.emitFile({ type: 'chunk' })`) while the graph is built;
    // the graph is built again with them until no new ones turn up.
    let mut entries = job.entries.clone();
    let mut entry_names: Vec<Option<String>> = vec![None; entries.len()];
    let mut seen_chunks: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Some(federation) = &options.federation {
        if let Err(message) = federation.read_types(job.watch) {
            eprintln!("error: {message}");
            return outcome;
        }
    }
    let graph = loop {
        let graph = match &options.federation {
            Some(federation) => match federation.build_graph(cwd, &entries, options) {
                Ok(graph) => graph,
                Err(problems) => {
                    for d in &problems {
                        eprintln!("error: {}", d.message);
                    }
                    outcome.error = Some(problems.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("\n"));
                    return outcome;
                }
            },
            None => build(cwd, &entries, options),
        };
        let Some(host) = plugin_host else { break graph };
        match host.emitted_chunks() {
            Ok(list) => {
                let fresh: Vec<_> = list.into_iter().filter(|c| seen_chunks.insert(c.reference.clone())).collect();
                if fresh.is_empty() {
                    break graph;
                }
                for chunk in fresh {
                    entries.push(chunk.id);
                    entry_names.push(Some(chunk.file_name));
                }
            }
            Err(message) => {
                eprintln!("error: {message}");
                return outcome;
            }
        }
    };
    // What a watching run follows. A build that is the whole run (see the end of this function) has no use for the list, and
    // making it asks the file system about every module.
    if job.watch || job.serve.is_some() || job.options.cache.is_some() || job.host.is_some() || job.more_builds {
        // A module with a stamp was read from a file: asking the file system about each again costs a rebuild of a large project.
        outcome.watched = graph.modules.iter().filter(|m| m.stamp.is_some() || m.path.is_file()).map(|m| m.path.clone()).collect();
        // What the resolver read about packages (`exports`, `sideEffects`, `type`) decides how modules are built.
        let mut package_dirs: Vec<&std::path::Path> = graph.modules.iter().filter_map(|m| m.package.as_ref().map(|p| p.dir.as_path())).collect();
        package_dirs.sort();
        package_dirs.dedup();
        outcome.watched.extend(package_dirs.into_iter().map(|d| d.join("package.json")).filter(|p| p.is_file()));
        // A file that failed to parse is not in the graph, and is the one to watch for the fix.
        for d in &graph.diagnostics {
            if let Some(file) = &d.file {
                if file.is_file() && !outcome.watched.contains(file) {
                    outcome.watched.push(file.clone());
                }
            }
        }
        outcome.watched.extend(job.workers.watched.lock().unwrap().drain(..));
        outcome.optional.extend(graph.watch_dirs.iter().cloned());
        // (The files of `--loader:.node=copy` are no modules.)
        outcome.optional.extend(graph.modules.iter().flat_map(|m| &m.edges).filter_map(|edge| if let rathkit_pack::graph::Edge::External(path) = edge { graph.copies.has(path).then(|| std::path::PathBuf::from(path)) } else { None }));
    }
    if let Some(host) = plugin_host {
        outcome.optional.extend(host.watch_files());
        let failure = graph.diagnostics.iter().find(|d| d.severity == Severity::Error).map(|d| d.message.clone());
        if let Err(message) = host.module_graph(&graph, &entries) {
            eprintln!("error: {message}");
        }
        let _ = host.build_end(failure.as_deref());
        // webpack's `optimization.splitChunks.cacheGroups` the config lists: every group's `test` runs here, once for all the modules,
        // and the bundler is told which groups each module matches. Without such groups nothing happens.
        if !host.info.split_groups.is_empty() && bundle_options.splitting {
            let modules: Vec<&rathkit_pack::graph::Module> = graph.modules.iter().filter(|m| host.info.groups_take_all || m.css.is_none() && m.asset.is_none()).collect();
            let paths: Vec<String> = modules.iter().map(|m| m.path.to_string_lossy().into_owned()).collect();
            match host.split_matches(&paths) {
                Ok((groups, found, with_imports, takes_entry)) => {
                    let mut groups = rathkit_pack::bundle::ModuleGroups { groups, matches: Default::default(), take_all: host.info.groups_take_all, with_imports, takes_entry };
                    for (module, hits) in modules.iter().zip(found) {
                        if !hits.is_empty() {
                            groups.matches.insert(module.path.clone(), hits);
                        }
                    }
                    bundle_options.module_groups = groups;
                }
                Err(message) => eprintln!("warning: optimization.splitChunks.cacheGroups: {message}; the chunks are made without them"),
            }
        } else if !host.info.split_groups.is_empty() {
            eprintln!("warning: optimization.splitChunks.cacheGroups only shape the chunks with --splitting ; this build makes one file");
        }
    }
    if entries.len() > job.entries.len() {
        // Every chunk a plugin asked for is a file of its own.
        bundle_options.splitting = true;
    }
    // `--preserve-modules`: every module of the project is an entry too, so each keeps all its exports and has a file of its own.
    let mut graph = if bundle_options.preserve_modules {
        bundle_options.preserve_entries = entries.len();
        let known: std::collections::HashSet<&std::path::Path> = graph.entries.iter().map(|&e| graph.module(e).path.as_path()).collect();
        let more: Vec<String> = graph
            .modules
            .iter()
            .filter(|m| {
                matches!(m.kind, rathkit_pack::graph::ModuleKind::Esm | rathkit_pack::graph::ModuleKind::CommonJs)
                    && m.asset.is_none()
                    && m.css.is_none()
                    && m.path.is_file()
                    && !m.path.components().any(|c| c.as_os_str() == "node_modules")
                    && !known.contains(m.path.as_path())
            })
            .map(|m| m.path.to_string_lossy().into_owned())
            .collect();
        if more.is_empty() {
            graph
        } else {
            entries.extend(more);
            entry_names.resize(entries.len(), None);
            build(cwd, &entries, options)
        }
    } else {
        graph
    };
    if options.federation.is_some() {
        // The runtime's own entry follows the application's.
        entry_names.push(None);
    }
    bundle_options.entry_names = entry_names;
    // (Not where a file is known by what its exports are: a script with a name, a `.cjs`, or a module that is replaced in a page.)
    let is_program = matches!(bundle_options.format, rathkit_pack::bundle::Format::Esm | rathkit_pack::bundle::Format::Iife) && bundle_options.global_name.is_none() && bundle_options.universal.is_none();
    if is_program && !bundle_options.hmr && !bundle_options.preserve_modules && options.federation.is_none() && !options.alone {
        graph.plain_entries();
    }
    // A big file is parsed in segments, in the memory of several threads, and put together in that of one. What the others hold is not used again
    // when the modules are only written out. A minified build needs as much again for its own trees.
    if !bundle_options.minify.any() && graph.modules.iter().any(|m| m.source.len() >= rathkit_pack::parser::IN_SEGMENTS) {
        rathkit_pack::watch::return_freed_memory();
    }
    if timing {
        let patched = if rathkit_pack::graph::PATCHED_BUILDS.load(std::sync::atomic::Ordering::Relaxed) > patched_before { ", patched" } else { "" };
        eprintln!("  graph: {:.1} ms ({} modules{patched}){}", started.elapsed().as_secs_f64() * 1000.0, graph.modules.len(), rathkit_pack::par::memory_note());
    }
    let linked_at = Instant::now();
    let linked = rathkit_pack::link::link(&graph);
    if timing {
        eprintln!("  link: {:.1} ms{}", linked_at.elapsed().as_secs_f64() * 1000.0, rathkit_pack::par::memory_note());
    }
    let mut failed = false;
    let mut error_texts: Vec<String> = Vec::new();
    for d in graph.diagnostics.iter().chain(&linked.diagnostics) {
        let label = if d.severity == Severity::Error { failed = true; "error" } else { "warning" };
        let place = match (&d.file, d.pos) {
            (Some(file), Some(pos)) => {
                let text = match &options.typed {
                    Some(typed) if typed.0 == **file => typed.1.clone(),
                    _ => std::fs::read_to_string(file).unwrap_or_default(),
                };
                let before = &text.as_bytes()[..(pos as usize).min(text.len())];
                let line = before.iter().filter(|&&b| b == b'\n').count() + 1;
                let col = before.iter().rev().take_while(|&&b| b != b'\n').count() + 1;
                format!("{}:{line}:{col}: ", file.strip_prefix(cwd).unwrap_or(file).display())
            }
            (Some(file), None) => format!("{}: ", file.strip_prefix(cwd).unwrap_or(file).display()),
            _ => String::new(),
        };
        eprintln!("{place}{label}: {}", d.message);
        if d.severity == Severity::Error {
            error_texts.push(format!("{place}{}", d.message));
        }
    }
    if failed {
        outcome.error = Some(error_texts.join("\n"));
        // The modules that did build are good for the next try.
        if let Some(cache) = &job.options.cache {
            cache.store(graph);
        }
        return outcome;
    }
    // (A bundle of Rollup's function is read first, and written later by other runs.)
    if plugin_host.is_some() && std::env::var_os("RATHKIT_READ_ONLY").is_some_and(|on| on == "1") {
        outcome.ok = true;
        return outcome;
    }
    let shake_at = Instant::now();
    // (A script without a name has nobody to hand its exports to.)
    bundle_options.unread_entries |= bundle_options.format == rathkit_pack::bundle::Format::Iife && bundle_options.global_name.is_none() && bundle_options.scripts.as_ref().is_none_or(|scripts| scripts.around.is_none());
    let entry_exports = !bundle_options.unread_entries;
    let shaken = if job.treeshake { rathkit_pack::shake::shake_entries(&graph, &linked, entry_exports) } else { rathkit_pack::shake::keep_everything(&graph) };
    if timing {
        eprintln!("  shake: {:.1} ms{}", shake_at.elapsed().as_secs_f64() * 1000.0, rathkit_pack::par::memory_note());
    }
    let bundle_at = Instant::now();
    // Files written beside the output (style sheets) are named after it.
    if let Some(name) = outfile.as_ref().and_then(|f| std::path::Path::new(f).file_name()) {
        bundle_options.file_name = Some(name.to_string_lossy().into_owned());
    } else if outfile.is_none() && job.config_file.as_deref().is_some_and(is_webpack_config) {
        // webpack and Rspack name the chunk of the default entry `main` (`[name].js`); a page template written for
        // them (`<script src="./main.js">`) depends on it.
        bundle_options.file_name = Some("main.js".to_string());
    }
    if bundle_options.sourcemap != rathkit_pack::bundle::SourceMapMode::None && job.serve.is_none() {
        // The map names the original files relative to where the output will be.
        let target = match (outdir, outfile) {
            (Some(dir), _) => Some(std::path::PathBuf::from(dir)),
            (None, Some(file)) => std::path::Path::new(file).parent().map(|p| p.to_path_buf()),
            _ => None,
        };
        match target {
            Some(dir) => {
                let dir = if dir.as_os_str().is_empty() { cwd.clone() } else { dir };
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    eprintln!("{}: {e}", dir.display());
                    return outcome;
                }
                // (`RATHKIT_MAP_BASE`: the folder the files go to from here, which need not be there yet.)
                let base = std::env::var_os("RATHKIT_MAP_BASE").filter(|base| !base.is_empty()).map(std::path::PathBuf::from);
                bundle_options.map_base = base.or_else(|| std::fs::canonicalize(&dir).ok().map(|c| rathkit_pack::resolve::without_verbatim_prefix(&c)));
            }
            None if bundle_options.sourcemap != rathkit_pack::bundle::SourceMapMode::Inline => {
                eprintln!("error: --sourcemap writes a file next to the output; give --outfile or --outdir, or use --sourcemap=inline");
                return outcome;
            }
            None => {}
        }
    }
    if let Some(federation) = &options.federation {
        federation.remember(&bundle_options);
    }
    // A browser asks for a source map when its developer tools are open: the server makes it then, and most builds never do.
    let making_maps = job.serve.as_ref().is_some_and(|state| state.making_maps());
    let map_later = job.serve.is_some() && bundle_options.sourcemap == rathkit_pack::bundle::SourceMapMode::Linked && plugin_host.is_none() && job.metafile.is_none() && options.federation.is_none();
    if making_maps {
        // What is kept with the modules is for the builds without a map, which are most of them.
        bundle_options.keep_scans = false;
    }
    if map_later && !making_maps {
        bundle_options.sourcemap = rathkit_pack::bundle::SourceMapMode::None;
        bundle_options.map_later = true;
    }
    if let (Some(state), true, false) = (&job.serve, bundle_options.hmr, making_maps) {
        let state = state.clone();
        let ready = state.clone();
        bundle_options.on_modules = Some(std::sync::Arc::new(move |modules| ready.modules_ready(modules)));
    }
    // The map of a build that writes one file, and that nothing else reads, goes to the disk while the code is minified.
    let map_file = match (outfile, outdir) {
        (Some(file), None) if plugin_host.is_none() && job.serve.is_none() && !job.watch && job.metafile.is_none() && options.federation.is_none() => Some(std::sync::Arc::new(rathkit_pack::mapfile::MapFile::new(format!("{file}.map").into()))),
        _ => None,
    };
    bundle_options.map_file = map_file.clone();
    bundle_options.hash_later = plugin_host.as_ref().is_some_and(|host| host.has("renderChunk"));
    let mut result = rathkit_pack::bundle::bundle_once(&mut graph, &linked, &shaken, &bundle_options);
    if let Ok(output) = &mut result {
        // What the workers copy goes beside the rest.
        for (name, data) in job.workers.files.lock().unwrap().drain(..) {
            if !output.files.iter().any(|f| f.name == name) {
                output.files.push(rathkit_pack::bundle::OutputFile { name, code: String::new(), map: None, data: Some(data), original: None, title: None });
            }
        }
    }
    if let (Ok(output), Some(federation)) = (&mut result, &options.federation) {
        if let Err(message) = federation.finish(output, bundle_options.hot, job.watch) {
            result = Err(vec![rathkit_pack::graph::Diagnostic { severity: Severity::Error, message, file: None, pos: None }]);
        }
    }
    if timing {
        eprintln!("  bundle (all chunks): {:.1} ms{}", bundle_at.elapsed().as_secs_f64() * 1000.0, rathkit_pack::par::memory_note());
    }
    // Plugins get the finished chunks (renderChunk), then the whole output (generateBundle).
    let mut written_names: Vec<String> = Vec::new();
    let format = format_name(bundle_options.format);
    let result = match (result, plugin_host) {
        (Ok(mut output), Some(host)) => {
            let dir = outdir.clone().or_else(|| outfile.as_ref().and_then(|f| std::path::Path::new(f).parent().map(|p| p.to_string_lossy().into_owned())));
            match rathkit_pack::plugins::post_process(host, &mut output, format, dir.as_deref()) {
                Ok(()) => {
                    written_names = output.files.iter().map(|f| f.name.clone()).collect();
                    Ok(output)
                }
                Err(message) => Err(vec![rathkit_pack::graph::Diagnostic { severity: Severity::Error, message, file: None, pos: None }]),
            }
        }
        (other, _) => other,
    };
    if let (Ok(output), Some(_)) = (&result, &job.metafile) {
        // The files go to the output folder; what was written is known when the build is over (see `finish_outputs`).
        let folder = match (outdir, outfile, &job.serve) {
            (_, _, Some(_)) => None,
            (Some(dir), _, None) => Some(std::path::PathBuf::from(dir)),
            (None, Some(file), None) => Some(std::path::Path::new(file).parent().map(|p| p.to_path_buf()).unwrap_or_default()),
            _ => None,
        };
        *DESCRIBED.lock().unwrap() = Some((rathkit_pack::metafile::build(&graph, output, cwd, folder.as_deref()), folder.is_some()));
    }
    // The dev server keeps the build in memory instead of writing it.
    if let Some(state) = &job.serve {
        match result {
            // The code is what the pages have already.
            Ok(output) if making_maps => {
                state.add_files(output.files.into_iter().filter_map(|f| f.map.map(|map| (format!("{}.map", f.name), map.into_bytes()))).collect());
                outcome.ok = true;
            }
            Err(_) if making_maps => {}
            Ok(output) => {
                let entries = output.chunks.iter().filter(|c| c.is_entry).filter_map(|c| c.facade_module.as_ref().map(|m| (std::path::PathBuf::from(m), c.file.clone()))).collect();
                state.maps_later(if map_later { output.files.iter().filter(|f| f.data.is_none()).map(|f| format!("{}.map", f.name)).collect() } else { Default::default() });
                let mut files = Vec::new();
                for f in output.files {
                    if let Some(map) = f.map {
                        files.push((format!("{}.map", f.name), map.into_bytes()));
                    }
                    files.push((f.name, f.data.unwrap_or_else(|| f.code.into_bytes())));
                }
                state.publish(files, entries);
                if let Some(modules) = output.hmr.as_ref().filter(|_| !state.modules_published_early()) {
                    state.publish_modules(modules);
                }
                outcome.ok = true;
            }
            Err(diagnostics) => {
                let text = diagnostics.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("\n");
                eprintln!("error: {text}");
                outcome.error = Some(text);
            }
        }
        if let Some(cache) = &job.options.cache {
            cache.store(graph);
        }
        return outcome;
    }
    // A build that would write over one of its own input files stops, as esbuild does (`--allow-overwrite` says it is meant).
    if let (Ok(output), false) = (&result, job.allow_overwrite) {
        let real = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| rathkit_pack::graph::absolute(cwd, &p.to_string_lossy()));
        let mut planned: Vec<std::path::PathBuf> = Vec::new();
        match (&outdir, &outfile) {
            (Some(dir), _) => planned.extend(output.files.iter().map(|f| std::path::Path::new(dir).join(&f.name))),
            (None, Some(file)) => planned.push(std::path::PathBuf::from(file)),
            _ => {}
        }
        // Only a file that exists can be one of the inputs, and a module is the same file as a planned output only if the names agree
        // (compared without case, for the file systems that ignore it), so only those are resolved to their real paths: resolving
        // every module of the build cost about 3 microseconds each, which small builds felt.
        let planned: Vec<std::path::PathBuf> = planned.iter().filter(|p| p.exists()).map(|p| real(p)).collect();
        let name_of = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().to_lowercase());
        let planned_names: Vec<Option<String>> = planned.iter().map(|p| name_of(p)).collect();
        let same_name = |m: &std::path::Path| !planned.is_empty() && planned_names.contains(&name_of(m));
        if let Some(module) = graph.modules.iter().find(|m| same_name(&m.path) && planned.contains(&real(&m.path))) {
            eprintln!("error: refusing to overwrite the input file {} (pass --allow-overwrite to do it anyway)", module.path.display());
            return outcome;
        }
        outcome.rewritten = planned;
    }
    let mut status = match result {
        Ok(output) if outdir.is_some() => {
            let dir = std::path::PathBuf::from(outdir.clone().unwrap());
            if let Err(e) = std::fs::create_dir_all(&dir) {
                eprintln!("{}: {e}", dir.display());
                return outcome;
            }
            // The empty scripts that style sheets of a page get as entries are not files of the build.
            let stand_ins = stand_in_scripts(job, &output);
            written_names.retain(|n| !stand_ins.contains(n));
            for file in &output.files {
                if stand_ins.contains(&file.name) {
                    continue;
                }
                if let Err(e) = write_output(&dir, file) {
                    eprintln!("{}: {e}", file.name);
                    return outcome;
                }
                let kind = rathkit_pack::written::kind_of(&output, file);
                rathkit_pack::written::record(&dir.join(&file.name), kind, file.data.as_ref().map_or(file.code.len(), |d| d.len()) as u64);
                if let Some(map) = &file.map {
                    if let Err(e) = rathkit_pack::watch::write(&dir.join(format!("{}.map", file.name)), map.as_bytes()) {
                        eprintln!("{}.map: {e}", file.name);
                        return outcome;
                    }
                    rathkit_pack::written::record(&dir.join(format!("{}.map", file.name)), rathkit_pack::written::Kind::Map, map.len() as u64);
                }
                println!("{}  {:.1} KB", dir.join(&file.name).display(), file.data.as_ref().map_or(file.code.len(), |d| d.len()) as f64 / 1024.0);
            }
            if let Err(message) = write_pages(job, &dir, &output) {
                eprintln!("error: {message}");
                return outcome;
            }
            ExitCode::SUCCESS
        }
        Ok(output) => match outfile {
            Some(path) => match write_outfile(&output, path, map_file.as_deref()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{path}: {e}");
                    ExitCode::FAILURE
                }
            },
            None => {
                print!("{}", output.code());
                ExitCode::SUCCESS
            }
        },
        Err(diagnostics) => {
            for d in diagnostics {
                eprintln!("error: {}", d.message);
            }
            ExitCode::FAILURE
        }
    };
    if let Some(map) = &map_file {
        // It is in place, or the build failed.
        map.discard();
    }
    if status == ExitCode::SUCCESS {
        if let Some((folder, ts_config, bundle)) = &job.dts {
            let base = match (outdir, outfile) {
                (Some(dir), _) => std::path::PathBuf::from(dir),
                (None, Some(file)) => std::path::Path::new(file).parent().map(|p| p.to_path_buf()).unwrap_or_default(),
                _ => cwd.to_path_buf(),
            };
            let target = folder.as_deref().map_or(base, std::path::PathBuf::from);
            match rathkit_pack::dts::emit(&job.entries.iter().map(|e| cwd.join(e)).collect::<Vec<_>>(), &target, ts_config.as_deref(), *bundle, cwd) {
                Ok(done) => {
                    for message in &done.messages {
                        eprintln!("types: {message}");
                    }
                    for name in &done.files {
                        let file = target.join(name);
                        rathkit_pack::written::record(&file, rathkit_pack::written::Kind::Dts, std::fs::metadata(&file).map_or(0, |m| m.len()));
                    }
                    println!("{}  {} declaration file{}", target.display(), done.files.len(), if done.files.len() == 1 { "" } else { "s" });
                }
                Err(message) => {
                    eprintln!("error: --dts: {message}");
                    status = ExitCode::FAILURE;
                }
            }
        }
    }
    if status == ExitCode::SUCCESS {
        if let Some(host) = plugin_host {
            // `writeBundle` says where the files are: the output folder, which plugins read the files back from.
            let dir = match (outdir, outfile) {
                (Some(dir), _) => Some(std::path::absolute(dir).unwrap_or_else(|_| dir.into())),
                (None, Some(file)) => std::path::Path::new(file).parent().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())),
                _ => std::env::current_dir().ok(),
            };
            let dir = dir.map(|d| d.to_string_lossy().into_owned());
            if let Err(message) = host.write_bundle(&written_names, format, dir.as_deref()) {
                eprintln!("error: {message}");
            }
        }
    }
    outcome.ok = status == ExitCode::SUCCESS;
    // A build that is the whole run, with nothing to stop or clean up (no watching, no plugin process), leaves its graph, syntax trees and
    // text to the system rather than freeing them one allocation at a time, which takes a few percent of a small build. What was written
    // is written; the standard output is flushed on the way out.
    if job.options.cache.is_none() && job.host.is_none() && !job.more_builds {
        if let Err(message) = finish_outputs(job) {
            eprintln!("error: {message}");
            outcome.ok = false;
        }
        std::process::exit(if outcome.ok { 0 } else { 1 });
    }
    if let Some(cache) = &job.options.cache {
        cache.store(graph);
    }
    outcome
}

// ---- watching ---------------------------------------------------------------------------------

static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
fn catch_interrupt() {
    // `signal` is in the C library every program already links; no crate is needed to call it.
    unsafe extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }
    extern "C" fn on_interrupt(_: i32) {
        INTERRUPTED.store(true, std::sync::atomic::Ordering::SeqCst);
        // A wait on file events ends at once (this is a signal handler: the call only writes a byte to a pipe).
        rathkit_pack::watch::interrupt();
    }
    // SIGINT and SIGTERM.
    unsafe {
        signal(2, on_interrupt as extern "C" fn(i32) as usize);
        signal(15, on_interrupt as extern "C" fn(i32) as usize);
    }
}

#[cfg(not(unix))]
fn catch_interrupt() {}

/// What a file looked like the last time: modification time and size, or nothing if it was gone.
type Stamp = Option<(std::time::SystemTime, u64)>;

fn stamp(path: &std::path::Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
    if meta.is_dir() {
        // A directory (watched because `import.meta.glob` lists it) is what names it holds: its modification time is not trusted to
        // change when a file is added (NTFS updates it late) and its size says nothing.
        let mut names: Vec<std::ffi::OsString> = std::fs::read_dir(path).map(|d| d.filter_map(|e| e.ok().map(|e| e.file_name())).collect()).unwrap_or_default();
        names.sort();
        let mut hash = 0xcbf29ce484222325u64;
        for name in names {
            for byte in name.to_string_lossy().bytes().chain([0]) {
                hash = (hash ^ byte as u64).wrapping_mul(0x100000001b3);
            }
        }
        return Some((modified, hash));
    }
    Some((modified, meta.len()))
}

/// `--ready-file`: one line of JSON, written in one piece (to a file beside it that is then renamed, so a reader never sees half of it) when the
/// first build is over: `{"event":"ready","url":"http://localhost:5173/","port":5173,"ok":true,"watching":12}`. `url` and `port` are
/// there for `rkp serve` only; `ok` says whether that first build worked (a watcher is up either way, waiting for the fix).
fn write_ready(file: &std::path::Path, listening: Option<&(String, u16)>, watching: usize, ok: bool) -> Result<(), String> {
    let mut text = String::from("{\"event\":\"ready\"");
    if let Some((url, port)) = listening {
        text.push_str(&format!(",\"url\":{},\"port\":{port}", rathkit_pack::json::Json::String(url.clone())));
    }
    text.push_str(&format!(",\"ok\":{ok},\"watching\":{watching}}}\n"));
    let temp = file.with_extension("ready-tmp");
    let name = file.display();
    if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{name}: {e}"))?;
    }
    std::fs::write(&temp, text).and_then(|()| std::fs::rename(&temp, file)).map_err(|e| format!("{name}: {e}"))
}

/// Opens a page of the server in a browser: the program that `BROWSER` names (`none` for none), or the system's own way. Once: a server that starts
/// again after its config changed has its page open.
fn open_in_browser(server: &str, page: &str) {
    static OPENED: std::sync::Once = std::sync::Once::new();
    OPENED.call_once(|| {
        use std::process::{Command, Stdio};
        let url = if page.contains("://") { page.to_string() } else { format!("{}{}", server, page.trim_start_matches('/')).replace("//0.0.0.0:", "//localhost:") };
        let mut command = match std::env::var("BROWSER").ok().filter(|b| !b.is_empty()) {
            Some(browser) if browser == "none" => return,
            Some(browser) => Command::new(browser),
            None if cfg!(target_os = "macos") => Command::new("open"),
            None if cfg!(windows) => {
                let mut explorer = Command::new("rundll32");
                explorer.arg("url.dll,FileProtocolHandler");
                explorer
            }
            None => Command::new("xdg-open"),
        };
        match command.arg(&url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            // Waited for on a thread of its own, so that nothing is left of it when it is over.
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(e) => eprintln!("note: could not open {url} in a browser: {e}"),
        }
    });
}

/// The port of the server that is starting again, and with `--https` the one behind the proxy. Zero when there was none.
static LAST_PORTS: std::sync::Mutex<(u16, u16)> = std::sync::Mutex::new((0, 0));

/// Builds, then builds again for each line on the standard input, until that ends. For a program that has its own watcher, and plugins in it that know what changed
/// (`rkp exec ng serve`, src/plugins/angular.mjs). A line on the standard error says that a build is over and how.
fn build_when_asked(job: &Job) -> Done {
    rathkit_pack::watch::keep_freed_memory();
    if let Some(host) = &job.host {
        host.set_watch_mode(true);
    }
    let mut lines = std::io::stdin().lines();
    loop {
        rathkit_pack::reads::reset();
        let outcome = run_tracked(job);
        eprintln!("rkp:built {}", if outcome.ok { "well" } else { "with errors" });
        rathkit_pack::watch::after_build();
        if !matches!(lines.next(), Some(Ok(_))) || job.host.as_ref().is_some_and(|host| host.forget().is_err()) {
            break;
        }
    }
    if let Some(host) = &job.host {
        let _ = host.close_watcher();
        let _ = host.close_bundle();
        host.shutdown();
    }
    Done::Exit(ExitCode::SUCCESS)
}

/// Builds, then builds again whenever a file the build read changes, until interrupted. A change to
/// the config file starts the whole command again, since the plugins come from there.
fn watch_loop(job: std::sync::Arc<Job>) -> Done {
    use std::sync::atomic::Ordering;
    catch_interrupt();
    rathkit_pack::watch::keep_freed_memory();
    if job.serve.is_none() {
        rathkit_pack::watch::give_back_after_a_big_file();
    }
    if let Some(host) = &job.host {
        host.set_watch_mode(true);
    }
    // (The plugins of a program that runs this one are in no file.)
    // (The process that hosts the plugins has read the configuration, and starts us again when it changes.)
    let is_hosted = std::env::var_os("RATHKIT_BUILD_HOST").is_some();
    // It asks for a build of its own accord by writing this file: a plugin has said that a module is out of date.
    let asks = std::env::var_os("RATHKIT_REBUILD_FILE").map(std::path::PathBuf::from);
    let config_path = job.config_file.as_ref().filter(|f| *f != "rathkit:plugins" && !is_hosted).map(|f| job.cwd.join(f));
    // Kept for as long as the server runs: dropping it ends the HTTPS proxy.
    let mut _proxy = None;
    // Where the server is, once it is listening: the address of the page and its port.
    let mut listening: Option<(String, u16)> = None;
    let mut opening = None;
    // A server that starts again is where it was, for the pages that are open, also when any port would do.
    let (before, upstream_before) = *LAST_PORTS.lock().unwrap();
    let port = if job.bind.1 == 0 { before } else { job.bind.1 };
    // A file left by an earlier run must not be taken for this one's.
    if let Some(file) = &job.ready_file {
        let _ = std::fs::remove_file(job.cwd.join(file));
    }
    if let Some(state) = &job.serve {
        // Before the server listens: a page asked for from its first moment on is answered with the build, not with the sources.
        state.hold_files();
        match &job.https {
            // Opening the port takes the system a millisecond or two, which a small build does not take: the build does not wait for it (below).
            // Plugins do: they are told of the server before the first build.
            None if job.host.is_none() => {
                let (state, bind) = (state.clone(), (job.bind.0.clone(), port));
                opening = Some(std::thread::spawn(move || match rathkit_pack::serve::start(state, &bind.0, bind.1) {
                    Ok(port) => {
                        println!("rkp serving at http://{}:{port}/", bind.0);
                        (format!("http://{}:{port}/", bind.0), port)
                    }
                    Err(e) => {
                        eprintln!("error: cannot listen on {}:{}: {e}", bind.0, bind.1);
                        // Nobody could see the build: it is not waited for.
                        std::process::exit(1);
                    }
                }));
            }
            None => match (0..100).map(|n| port.saturating_add(n)).find_map(|port| match rathkit_pack::serve::start(state.clone(), &job.bind.0, port) {
                Err(e) if job.next_ports && e.kind() == std::io::ErrorKind::AddrInUse => None,
                result => Some(result),
            }).unwrap_or_else(|| Err(std::io::ErrorKind::AddrInUse.into())) {
                Ok(port) => {
                    println!("rkp serving at http://{}:{port}/", job.bind.0);
                    listening = Some((format!("http://{}:{port}/", job.bind.0), port));
                }
                Err(e) => {
                    eprintln!("error: cannot listen on {}:{port}: {e}", job.bind.0);
                    return Done::Exit(ExitCode::FAILURE);
                }
            },
            Some((cert, key)) => {
                let upstream = match rathkit_pack::serve::start_behind_proxy(state.clone(), &job.bind.0, upstream_before) {
                    Ok(port) => port,
                    Err(e) => {
                        eprintln!("error: cannot listen: {e}");
                        return Done::Exit(ExitCode::FAILURE);
                    }
                };
                match rathkit_pack::serve::start_https(&job.bind.0, port, upstream, cert.as_deref(), key.as_deref(), &job.cwd) {
                    Ok((proxy, port)) => {
                        LAST_PORTS.lock().unwrap().1 = upstream;
                        rathkit_pack::serve::configure(state, port, &job.bind.0);
                        println!("rkp serving at https://{}:{port}/", job.bind.0);
                        listening = Some((format!("https://{}:{port}/", job.bind.0), port));
                        _proxy = Some(proxy);
                    }
                    Err(message) => {
                        eprintln!("error: {message}");
                        return Done::Exit(ExitCode::FAILURE);
                    }
                }
            }
        }
    }
    let mut began = rathkit_pack::watch::file_clock();
    let mut outcome = run_tracked(&job);
    if let Some(state) = &job.serve {
        if let Some(message) = &outcome.error {
            state.set_error(message);
        }
        state.open_gate();
    }
    rathkit_pack::watch::after_build();
    if let Some(thread) = opening {
        listening = thread.join().ok();
    }
    let mut stamps: std::collections::HashMap<std::path::PathBuf, Stamp> = std::collections::HashMap::new();
    // A file seen for the first time is stamped as it was when the build began; if it changed after that, the next look rebuilds.
    let remember = |outcome: &Outcome, stamps: &mut std::collections::HashMap<std::path::PathBuf, Stamp>, began: std::time::SystemTime| {
        // A file the build read stays one that was there, whoever else names it.
        let read: std::collections::HashSet<_> = if outcome.optional.is_empty() { Default::default() } else { outcome.watched.iter().collect() };
        let optional = outcome.optional.iter().chain(job.restart_files.iter()).filter(|p| !read.contains(p)).collect();
        let pages = job.served_pages.iter().map(|page| &page.file);
        let paths = outcome.watched.iter().chain(outcome.optional.iter()).chain(config_path.iter()).chain(asks.iter()).chain(job.restart_files.iter()).chain(pages);
        let mut fresh = std::collections::HashSet::new();
        *stamps = carry_stamps(paths, stamps, &optional, began, &mut fresh);
        eprintln!("watching {} files (Ctrl-C to stop)", stamps.len());
        fresh
    };
    // The files the last rebuild saw for the first time. Whether one was written to after the build read it cannot be told from its time: the
    // system's clock for files is up to some milliseconds behind. An event that comes in after the build can tell.
    let mut fresh: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();
    remember(&outcome, &mut stamps, began);
    if let (Some(page), Some((url, _))) = (&job.open_page, &listening) {
        open_in_browser(url, page);
    }
    if let Some(file) = &job.ready_file {
        if let Err(message) = write_ready(&job.cwd.join(file), listening.as_ref(), stamps.len(), outcome.ok) {
            eprintln!("error: --ready-file: {message}");
            return Done::Exit(ExitCode::FAILURE);
        }
    }
    let mut restart = false;
    // Files under node_modules rarely change and are many: when polling they are looked at every 25th time.
    let in_node_modules = |path: &std::path::Path| path.components().any(|c| c.as_os_str() == "node_modules");
    // File-system events where the platform has them: a change is heard at once instead of at the next tick. Polling is the
    // fallback (no events here, or a limit was met) and, slowly, the safety net under events.
    let mut notifier = rathkit_pack::watch::Notifier::new();
    let mut synced = false;
    // Imports of unchanged modules are not looked up again while events tell of every file made or removed.
    let mut resolutions_dirty = false;
    if let (Some(cache), Some(_)) = (&job.options.cache, &notifier) {
        cache.reuse_resolutions(true);
    }
    let mut tick: u32 = 0;
    let mut last_full = Instant::now();
    while !INTERRUPTED.load(Ordering::SeqCst) {
        if let Some(n) = notifier.as_mut() {
            // Folders of files the last build read; a new one may have changed before it was watched, so it is looked at in full once.
            match n.watch(stamps.keys()) {
                Some(0) => {}
                Some(_) => synced = false,
                None => {
                    eprintln!("note: file events are not available here; polling instead");
                    notifier = None;
                    if let Some(cache) = &job.options.cache {
                        cache.reuse_resolutions(false);
                    }
                }
            }
        }
        // A page wants a source map: it is made from the modules that are kept, as they were for the files the pages have.
        if let Some(state) = job.serve.as_ref().filter(|state| state.take_map_request()) {
            if let Some(cache) = &job.options.cache {
                cache.changes_are_known(Some(Default::default()));
            }
            run_build(&job);
            if let Some(cache) = &job.options.cache {
                cache.changes_are_known(None);
            }
            state.maps_made();
        }
        // `Some` when events name the files to look at, `None` when all are looked at.
        let mut candidates: Option<std::collections::HashSet<std::path::PathBuf>> = None;
        let full_look;
        if let Some(n) = notifier.as_mut() {
            tick = tick.wrapping_add(1);
            // Nothing to do until a file event or the next full look is due; a signal ends the wait (see `catch_interrupt`).
            let wake = if synced { n.wait(last_full.elapsed().as_millis().min(2000).abs_diff(2000).max(1) as i32) } else { rathkit_pack::watch::Wake::Overflow };
            synced = true;
            match wake {
                rathkit_pack::watch::Wake::Timeout => {
                    // Events are trusted, but not blindly: everything is looked at every 2 seconds.
                    if last_full.elapsed() < std::time::Duration::from_millis(2000) {
                        continue;
                    }
                    last_full = Instant::now();
                    full_look = true;
                }
                rathkit_pack::watch::Wake::Overflow => full_look = true,
                rathkit_pack::watch::Wake::Paths(mut paths) => {
                    // A save is often several writes: take what follows until it is quiet.
                    let quiet_from = Instant::now();
                    // Writers that have closed their files are done: nothing is waited for then.
                    while quiet_from.elapsed() < std::time::Duration::from_millis(50) && !n.settled_among(|p| stamps.contains_key(p) || p.parent().is_some_and(|d| stamps.contains_key(d))) {
                        match n.wait(4) {
                            rathkit_pack::watch::Wake::Paths(more) => paths.extend(more),
                            _ => break,
                        }
                    }
                    for path in paths.iter().filter(|p| fresh.contains(*p)) {
                        if let Some(stamp) = stamps.get_mut(path).filter(|s| s.is_some()) {
                            *stamp = Some(NO_FILES);
                        }
                    }
                    fresh.clear();
                    // A path is a file that is watched, or a folder that is (a glob's) whose contents changed.
                    let mut set = std::collections::HashSet::new();
                    for path in paths {
                        let mut known = false;
                        if stamps.contains_key(&path) {
                            set.insert(path.clone());
                            known = true;
                        }
                        if let Some(parent) = path.parent() {
                            if stamps.contains_key(parent) {
                                set.insert(parent.to_path_buf());
                            }
                        }
                        // A file or folder no build read has appeared, gone or moved beside the ones that were: it may change where an
                        // import is found (`./a` is `a.ts` now, not `a.js`), though it starts no build by itself. An output that the
                        // last build wrote over itself is not one: with the output beside the sources that is every build.
                        if !known && !path.extension().is_some_and(|e| e == "map") && !outcome.rewritten.contains(&path) {
                            resolutions_dirty = true;
                        }
                    }
                    if set.is_empty() {
                        continue;
                    }
                    candidates = Some(set);
                    full_look = false;
                }
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(80));
            tick = tick.wrapping_add(1);
            full_look = tick % 25 == 0;
        }
        let look = |stamps: &std::collections::HashMap<std::path::PathBuf, Stamp>| -> Vec<(std::path::PathBuf, &'static str)> {
            stamps
                .iter()
                .filter(|(path, _)| match &candidates {
                    Some(set) => set.contains(*path),
                    None => full_look || notifier.is_some() || !in_node_modules(path),
                })
                .filter_map(|(path, old)| {
                    let now = stamp(path);
                    if now == *old { None } else { Some((path.clone(), if old.is_none() { "create" } else if now.is_none() { "delete" } else { "update" })) }
                })
                .collect()
        };
        let mut changed = look(&stamps);
        if changed.is_empty() {
            continue;
        }
        if notifier.is_none() {
            // An editor often writes a file in several steps; let it finish.
            std::thread::sleep(std::time::Duration::from_millis(40));
            changed = look(&stamps);
        }
        changed.sort();
        if config_path.as_ref().is_some_and(|c| changed.iter().any(|(p, _)| p == c)) || changed.iter().any(|(p, _)| job.restart_files.contains(p)) {
            eprintln!("the config changed; starting again");
            restart = true;
            break;
        }
        // A page that names other scripts than those that are built. (One that cannot be read, or has no script, is being written.)
        let named = |page: &ServedPage| page.files.is_some() && page_files(&page.file, &job.cwd).is_ok_and(|files| !files.is_empty() && Some(&files) != page.files.as_ref());
        if let Some(page) = job.served_pages.iter().filter(|page| changed.iter().any(|(p, _)| *p == page.file)).find(|page| named(page)) {
            eprintln!("the scripts of {} changed; starting again", page.file.strip_prefix(&job.cwd).unwrap_or(&page.file).display());
            restart = true;
            break;
        }
        for (path, _) in changed.iter().filter(|(path, _)| asks.as_ref() != Some(path)) {
            eprintln!("changed: {}", path.strip_prefix(&job.cwd).unwrap_or(path).display());
        }
        let looked_again = resolutions_dirty || changed.iter().any(|(p, e)| *e != "update" || p.extension().is_some_and(|x| x == "json"));
        if looked_again {
            resolutions_dirty = false;
            if let Some(cache) = &job.options.cache {
                cache.forget_resolutions();
            }
        }
        // A package.json decides how its modules are built, so modules kept from before may be out of date.
        if changed.iter().any(|(p, _)| p.file_name().is_some_and(|n| n == "package.json")) {
            if let Some(cache) = &job.options.cache {
                cache.clear();
            }
        }
        // Plugins may say which modules a changed file means for the page (`handleHotUpdate`); with none, the page is left as it is.
        let mut chosen: Option<Vec<String>> = None;
        if let Some(host) = &job.host {
            let list: Vec<(String, &str)> = changed.iter().map(|(p, e)| (p.to_string_lossy().into_owned(), *e)).collect();
            if let Err(message) = host.watch_change(&list) {
                eprintln!("error: {message}");
            }
            if job.serve.is_some() {
                let answers: Vec<Option<Vec<String>>> = list.iter().map(|(path, event)| host.hot_update(path, event).unwrap_or_default()).collect();
                if answers.iter().any(Option::is_some) {
                    // A file no plugin has an answer for stands for itself.
                    chosen = Some(answers.into_iter().zip(&list).flat_map(|(answer, (path, _))| answer.unwrap_or_else(|| vec![path.clone()])).collect());
                }
            }
        }
        let suppressed = chosen.as_ref().is_some_and(Vec::is_empty);
        // What the page is told of: the modules the plugins chose, or the files.
        let told: Vec<std::path::PathBuf> = chosen.as_ref().map_or_else(|| changed.iter().map(|(p, _)| p.clone()).collect(), |ids| ids.iter().map(std::path::PathBuf::from).collect());
        // What the files look like now is what this build will see (or something older, which the next look catches).
        for (path, _) in &changed {
            stamps.insert(path.clone(), stamp(path));
        }
        let started = Instant::now();
        began = rathkit_pack::watch::file_clock();
        rathkit_pack::reads::remember_from(began);
        if let Some(state) = &job.serve {
            state.rebuild_for(changed.iter().map(|(p, _)| p.clone()).collect(), chosen);
            if job.bundle_options.hmr && job.host.is_none() && !looked_again && !suppressed {
                // A change inside a module (or a few) is sent now, from those files alone; the build follows.
                let one = |path: &std::path::PathBuf| rathkit_pack::bundle::hot_module(&job.cwd, path, &job.options, &job.bundle_options, &|p| state.module_is_esm(p));
                if let Some(fresh) = changed.iter().map(|(p, _)| one(p)).collect::<Option<Vec<_>>>() {
                    if state.send_ahead(&fresh) {
                        // The build that follows takes every core: the page (or what passes the message on to it) has its turn first.
                        std::thread::sleep(std::time::Duration::from_micros(300));
                    }
                }
            }
        }
        // With file events every change was heard: a module whose file is not among those that changed is not looked at again.
        if let (Some(cache), Some(_)) = (&job.options.cache, &notifier) {
            cache.changes_are_known(Some(changed.iter().map(|(p, _)| p.clone()).collect()));
        }
        rathkit_pack::reads::reset();
        outcome = run_tracked(&job);
        if let Some(cache) = &job.options.cache {
            cache.changes_are_known(None);
        }
        if let Some(state) = &job.serve {
            // Whatever way the build ended, files are served again.
            state.open_gate();
            let sent = state.take_early_sent();
            match &outcome.error {
                Some(message) => state.broadcast_error(message),
                None if sent => {}
                None if outcome.ok && !suppressed && state.hmr_active() => {
                    // Modules are replaced in the page; style sheets are swapped; any other file reloads it.
                    let (update, ids) = state.hmr_state().unwrap_or_default();
                    let is_sheet = |p: &std::path::PathBuf| p.extension().is_some_and(|e| e == "css");
                    if told.iter().all(|p| is_sheet(p) || ids.contains(&p.to_string_lossy().into_owned())) {
                        if let Some(json) = update {
                            state.broadcast(&json);
                        }
                        if told.iter().any(is_sheet) {
                            let files: Vec<String> = state.style_sheets().iter().map(|f| format!("{f:?}")).collect();
                            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
                            state.broadcast(&format!("{{\"type\":\"css-update\",\"files\":[{}],\"t\":{t}}}", files.join(",")));
                        }
                    } else {
                        state.broadcast("{\"type\":\"full-reload\"}");
                    }
                }
                None if outcome.ok && !suppressed => {
                    // Style sheets are swapped in place; anything else reloads the page.
                    let sheets_only = told.iter().all(|p| p.extension().is_some_and(|e| e == "css") && !p.to_string_lossy().ends_with(".module.css"));
                    if sheets_only {
                        let files: Vec<String> = state.style_sheets().iter().map(|f| format!("{f:?}")).collect();
                        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
                        state.broadcast(&format!("{{\"type\":\"css-update\",\"files\":[{}],\"t\":{t}}}", files.join(",")));
                    } else {
                        state.broadcast("{\"type\":\"full-reload\"}");
                    }
                }
                None => {}
            }
        }
        eprintln!("rebuilt in {:.0} ms", started.elapsed().as_secs_f64() * 1000.0);
        rathkit_pack::watch::after_build();
        fresh = remember(&outcome, &mut stamps, began);
    }
    if let Some(host) = &job.host {
        let _ = host.close_watcher();
        let _ = host.close_bundle();
        host.shutdown();
    }
    if let (true, Some(state)) = (restart, &job.serve) {
        LAST_PORTS.lock().unwrap().0 = listening.as_ref().map_or(0, |(_, port)| *port);
        state.stop();
    }
    if restart { Done::Restart } else { Done::Exit(if outcome.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }) }
}

/// A stamp no file has.
const NO_FILES: (std::time::SystemTime, u64) = (std::time::UNIX_EPOCH, u64::MAX);

/// The stamps to keep after a build: those already known stay; a file seen for the first time gets the stamp it has now, unless
/// it was written after the build began or at the same tick of the files' clock, and is not as the build read it: then it gets one no real file has,
/// so the next look finds it changed. So does a file that is gone by now: the build read it. Only the `optional` ones may be missing from the
/// start (a file a plugin waits for, a folder a glob names). `fresh` gets the files seen for the first time.
fn carry_stamps<'a>(paths: impl Iterator<Item = &'a std::path::PathBuf>, known: &std::collections::HashMap<std::path::PathBuf, Stamp>, optional: &std::collections::HashSet<&std::path::PathBuf>, began: std::time::SystemTime, fresh: &mut std::collections::HashSet<std::path::PathBuf>) -> std::collections::HashMap<std::path::PathBuf, Stamp> {
    let mut next = std::collections::HashMap::new();
    for path in paths {
        let kept = known.get(path).cloned().unwrap_or_else(|| {
            fresh.insert(path.clone());
            match stamp(path) {
                Some(now) if now.0 >= began && !rathkit_pack::reads::is_as_read(path, now) => Some(NO_FILES),
                None if !optional.contains(path) => Some(NO_FILES),
                now => now,
            }
        });
        next.insert(path.clone(), kept);
    }
    next
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_name_is_found_as_a_whole_in_a_page() {
        let page = "<link rel=\"stylesheet\" href=\"./chunk-sl2dizqm.css\"><script src=\"./m.js\">";
        assert!(!super::mentions_file(page, "m.css"));
        assert!(super::mentions_file(page, "chunk-sl2dizqm.css"));
        assert!(super::mentions_file("<link href=\"/assets/m.css\">", "m.css"));
        assert!(super::mentions_file("<link href='m.css'>", "m.css"));
    }

    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn a_file_written_during_the_build_is_found_changed_by_the_next_look() {
        let dir = std::env::temp_dir().join(format!("rkp-carry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (before, during) = (dir.join("before.js"), dir.join("during.js"));
        std::fs::write(&before, "1").unwrap();
        std::fs::write(&during, "1").unwrap();
        let (known, none) = (std::collections::HashMap::new(), std::collections::HashSet::new());
        let paths = [before.clone(), during.clone()];
        // The build began after `before` was written and before `during` was.
        let began = std::fs::metadata(&before).unwrap().modified().unwrap() + Duration::from_millis(20);
        std::fs::File::options().write(true).open(&during).unwrap().set_modified(began + Duration::from_secs(5)).unwrap();
        let next = carry_stamps(paths.iter(), &known, &none, began, &mut Default::default());
        assert_eq!(next[&before], stamp(&before));
        assert_ne!(next[&during], stamp(&during), "a file changed during the build must look changed");
        // The files' clock moves in steps: a file with the very time the build began at may have been written after the build read it.
        std::fs::File::options().write(true).open(&during).unwrap().set_modified(began).unwrap();
        assert_ne!(carry_stamps(paths.iter(), &known, &none, began, &mut Default::default())[&during], stamp(&during));
        // Unless the build read it, and it is as it was read.
        rathkit_pack::reads::remember_from(began);
        rathkit_pack::reads::read(&during).unwrap();
        assert_eq!(carry_stamps(paths.iter(), &known, &none, began, &mut Default::default())[&during], stamp(&during));
        // Written again with a later time, or while the clock stood still: with the same time and the same size.
        std::fs::File::options().write(true).open(&during).unwrap().set_modified(began + Duration::from_secs(60)).unwrap();
        assert_ne!(carry_stamps(paths.iter(), &known, &none, began, &mut Default::default())[&during], stamp(&during));
        rathkit_pack::reads::read(&during).unwrap();
        assert_eq!(carry_stamps(paths.iter(), &known, &none, began, &mut Default::default())[&during], stamp(&during));
        std::fs::write(&during, "2").unwrap();
        std::fs::File::options().write(true).open(&during).unwrap().set_modified(began + Duration::from_secs(60)).unwrap();
        assert_ne!(carry_stamps(paths.iter(), &known, &none, began, &mut Default::default())[&during], stamp(&during));
        // A build that began later sees both as they are.
        let later = carry_stamps(paths.iter(), &known, &none, SystemTime::now() + Duration::from_secs(120), &mut Default::default());
        assert_eq!(later[&during], stamp(&during));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_file_removed_right_after_the_build_that_read_it_is_found_changed_by_the_next_look() {
        // Neither is there: one was read by the build, the other is a path a plugin asked to be told about.
        let dir = std::env::temp_dir().join(format!("rkp-carry-gone-{}", std::process::id()));
        let (read, asked) = (dir.join("read.js"), dir.join("asked.js"));
        let paths = [read.clone(), asked.clone()];
        let optional = std::collections::HashSet::from([&asked]);
        let next = carry_stamps(paths.iter(), &std::collections::HashMap::new(), &optional, SystemTime::now(), &mut Default::default());
        assert_ne!(next[&read], stamp(&read), "a file that is gone since the build must look changed");
        assert_eq!(next[&asked], None);
        // Once the watcher knows that it is gone, it is no change any more.
        let known = std::collections::HashMap::from([(read.clone(), None)]);
        assert_eq!(carry_stamps(paths.iter(), &known, &optional, SystemTime::now(), &mut Default::default())[&read], None);
    }
}

/// Development aid: prints `OK` or `ERR <message>` for each TypeScript file, for comparison
/// with the TypeScript compiler's own parser (`tools/diff-ts.mjs`).
fn ts_verdicts(files: &[String]) -> ExitCode {
    for file in files {
        let Ok(src) = std::fs::read_to_string(file) else {
            println!("SKIP");
            continue;
        };
        let name = file.to_ascii_lowercase();
        let mut options = ParseOptions::new(true).typescript();
        if name.ends_with(".tsx") {
            options = options.with_jsx();
        }
        if name.ends_with(".d.ts") || name.ends_with(".d.mts") || name.ends_with(".d.cts") {
            options = ParseOptions::new(true).declaration_file();
        }
        match parse(&src, options) {
            Ok(_) => println!("OK"),
            Err(e) => println!("ERR {} @{}", e.message, e.pos),
        }
    }
    ExitCode::SUCCESS
}

/// Writes one output file (text or bytes) under `dir`, making the folders its name asks for.
/// `--outfile`: the first file of the output is the one named; style sheets and copied files go next to it.
fn write_outfile(output: &rathkit_pack::bundle::Output, path: &str, map_file: Option<&rathkit_pack::mapfile::MapFile>) -> std::io::Result<()> {
    use rathkit_pack::written::{Kind, kind_of, record};
    let target = std::path::Path::new(path);
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    rathkit_pack::watch::write(target, output.code().as_bytes())?;
    let first = output.files.first();
    record(target, first.map_or(Kind::Entry, |f| kind_of(output, f)), output.code().len() as u64);
    if let Some(map) = first.and_then(|f| f.map.as_ref()) {
        rathkit_pack::watch::write(std::path::Path::new(&format!("{path}.map")), map.as_bytes())?;
        record(std::path::Path::new(&format!("{path}.map")), Kind::Map, map.len() as u64);
    } else if let Some(len) = map_file.map_or(Ok(None), |map| map.keep())? {
        record(std::path::Path::new(&format!("{path}.map")), Kind::Map, len);
    }
    let dir = target.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    for f in output.files.iter().skip(1) {
        write_output(&dir, f)?;
        record(&dir.join(&f.name), kind_of(output, f), f.data.as_ref().map_or(f.code.len(), |d| d.len()) as u64);
        if let Some(map) = &f.map {
            rathkit_pack::watch::write(&dir.join(format!("{}.map", f.name)), map.as_bytes())?;
            record(&dir.join(format!("{}.map", f.name)), Kind::Map, map.len() as u64);
        }
    }
    Ok(())
}

/// The scripts that the style sheets of a page get when they are built as entries (ES modules): empty, so they are not written.
fn stand_in_scripts(job: &Job, output: &rathkit_pack::bundle::Output) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    if !job.bundle_options.splitting {
        return names;
    }
    for page in &job.pages {
        for (_, path) in &page.styles {
            if let Some(chunk) = output.chunks.iter().find(|c| c.is_entry && c.facade_module.as_ref().is_some_and(|m| same_file(std::path::Path::new(m), path))) {
                names.insert(chunk.file.clone());
                names.insert(format!("{}.map", chunk.file));
            }
        }
    }
    names
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).map(|c| rathkit_pack::resolve::without_verbatim_prefix(&c)).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

fn write_output(dir: &std::path::Path, file: &rathkit_pack::bundle::OutputFile) -> std::io::Result<()> {
    let target = dir.join(&file.name);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match &file.data {
        Some(bytes) => rathkit_pack::watch::write(&target, bytes),
        None => rathkit_pack::watch::write(&target, file.code.as_bytes()),
    }
}

/// Writes the ESTree of one file (or standard input) as JSON. A syntax error is written as
/// `{"error":..,"pos":..}` with a failing exit code.
fn estree_command(args: &[String]) -> ExitCode {
    use std::io::{Read, Write};
    let script_first = args.iter().any(|a| a == "--script");
    let Some(file) = args.iter().find(|a| *a == "-" || !a.starts_with("--")) else { return ExitCode::from(2) };
    let mut src = String::new();
    let read = if file == "-" { std::io::stdin().read_to_string(&mut src).map(|_| ()) } else { std::fs::read_to_string(file).map(|s| src = s) };
    if let Err(e) = read {
        eprintln!("{file}: {e}");
        return ExitCode::from(2);
    }
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    match rathkit_pack::estree::to_json(&src, script_first) {
        Ok(json) => {
            let _ = out.write_all(json.as_bytes());
            ExitCode::SUCCESS
        }
        Err(e) => {
            let message = format!("{:?}", e.message);
            let _ = write!(out, "{{\"error\":{message},\"pos\":{}}}", e.pos);
            ExitCode::from(1)
        }
    }
}

/// Writes the names a file uses without declaring them, as a JSON array.
fn globals_command(file: &str) -> ExitCode {
    use std::io::{Read, Write};
    let mut src = String::new();
    let read = if file == "-" { std::io::stdin().read_to_string(&mut src).map(|_| ()) } else { std::fs::read_to_string(file).map(|s| src = s) };
    if let Err(e) = read {
        eprintln!("{file}: {e}");
        return ExitCode::from(2);
    }
    match rathkit_pack::estree::free_variables(&src) {
        Ok(names) => {
            let items: Vec<String> = names.iter().map(|n| format!("{n:?}")).collect();
            let _ = write!(std::io::stdout(), "[{}]", items.join(","));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{file}: {}", e.message);
            ExitCode::from(1)
        }
    }
}

/// Answers parse requests from the plugin host until its pipe closes. A request is a header line
/// `KIND LENGTH` (`m` module first, `s` script first, `g` free variables) and then LENGTH bytes of source;
/// the answer is `LENGTH` on a line and then that many bytes of JSON.
fn estree_server() -> ExitCode {
    use std::io::{BufRead, Read, Write};
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut header = String::new();
    loop {
        header.clear();
        if input.read_line(&mut header).unwrap_or(0) == 0 {
            return ExitCode::SUCCESS;
        }
        let mut parts = header.split_whitespace();
        let (Some(kind), Some(length)) = (parts.next(), parts.next().and_then(|n| n.parse::<usize>().ok())) else { return ExitCode::from(2) };
        let mut bytes = vec![0u8; length];
        if input.read_exact(&mut bytes).is_err() {
            return ExitCode::from(2);
        }
        let src = String::from_utf8_lossy(&bytes).into_owned();
        let reply = match kind {
            "g" => match rathkit_pack::estree::free_variables(&src) {
                Ok(names) => format!("[{}]", names.iter().map(|n| format!("{n:?}")).collect::<Vec<_>>().join(",")),
                Err(e) => format!("{{\"error\":{:?},\"pos\":{}}}", e.message, e.pos),
            },
            _ => match rathkit_pack::estree::to_json(&src, kind == "s") {
                Ok(json) => json,
                Err(e) => format!("{{\"error\":{:?},\"pos\":{}}}", e.message, e.pos),
            },
        };
        if write!(out, "{}\n{reply}", reply.len()).and_then(|()| out.flush()).is_err() {
            return ExitCode::SUCCESS;
        }
    }
}
