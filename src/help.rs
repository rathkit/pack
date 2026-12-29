//! `rkp --help` and the help of each command. The options are lines of `help.txt`, which the documentation is made from and which
//! `tools/check-options.mjs` compares with what the parser takes.

const OPTIONS: &str = include_str!("help.txt");
const COLUMNS: usize = 100;

const COMMANDS: &str = "\
rkp: a JavaScript, TypeScript and CSS bundler

Commands:
  rkp bundle ENTRY... --outfile FILE | --outdir DIR   build
  rkp serve ENTRY... [--hmr]                          development server
  rkp migrate [DIR] [--write] [--no-run]              the rkp commands for a project that uses esbuild, Vite, webpack or Rollup
  rkp exec COMMAND [ARGUMENTS]...                     run a framework's own command (astro build) with rkp in place of Vite's builds
  rkp analyze META.json [--outfile REPORT.html]       a page that shows what is in a build (made with --metafile META.json)
  rkp check FILE.ts...                                runs the optional checker, if it is installed (it finds some mistakes in types; keep tsc)
  rkp --version

Examples:
  rkp bundle src/main.ts --outfile dist/app.mjs --minify --sourcemap
  rkp bundle index.html --outdir dist --minify --splitting --platform-browser
  rkp bundle src/index.ts --outdir dist --format esm,cjs --packages external --dts-bundle --write-exports
  rkp serve index.html --hmr

`rkp bundle --help` and `rkp serve --help` list the options. A failed build ends with exit code 1, a wrong command line with 2.
";

/// What `rkp --help` prints.
pub fn commands() -> &'static str {
    COMMANDS
}

/// The options with their explanations: those of `rkp serve` first and those of a build after them, or those of a build alone.
pub fn options(serve: bool) -> String {
    let usage = if serve { "usage: rkp serve ENTRY... [OPTIONS]\n" } else { "usage: rkp bundle ENTRY... --outfile FILE | --outdir DIR [OPTIONS]\n" };
    let (server, build): (Vec<_>, Vec<_>) = sections().into_iter().filter(|(title, _)| *title != "JavaScript API only").partition(|(title, _)| *title == "Development server");
    let mut out = usage.to_string();
    out.push_str("`--name VALUE` can be written `--name=VALUE`. An option that ends in `...` can be given more than once.\n");
    for (title, lines) in server.into_iter().filter(|_| serve).chain(build) {
        out.push_str(&format!("\n{title}:\n"));
        for (option, about) in lines {
            out.push_str(&format!("  {option}\n"));
            wrap(about, &mut out);
        }
    }
    out
}

/// The sections of `help.txt`: a title, and each option with what it does.
fn sections() -> Vec<(&'static str, Vec<(&'static str, &'static str)>)> {
    OPTIONS
        .split("\n# ")
        .skip(1)
        .map(|section| {
            let (title, lines) = section.split_once('\n').unwrap_or((section, ""));
            (title.trim(), lines.lines().filter_map(|line| line.split_once(" | ").and_then(|(option, rest)| Some((option, rest.split_once("| ")?.1)))).collect())
        })
        .collect()
}

fn wrap(text: &str, out: &mut String) {
    const INDENT: usize = 6;
    let mut width = 0;
    for word in text.split(' ') {
        let letters = word.chars().count();
        if width > 0 && width + 1 + letters > COLUMNS {
            out.push('\n');
            width = 0;
        }
        if width == 0 {
            out.push_str(&" ".repeat(INDENT));
            width = INDENT;
        } else {
            out.push(' ');
            width += 1;
        }
        out.push_str(word);
        width += letters;
    }
    out.push('\n');
}

/// The options as they are written, `--define KEY=VALUE...`.
fn written() -> impl Iterator<Item = &'static str> {
    sections().into_iter().flat_map(|(_, lines)| lines).map(|(option, _)| option).filter(|option| option.starts_with("--"))
}

/// Whether an option (without its dashes) takes a value, and then whether it can be given more than once.
pub fn takes_value(name: &str) -> Option<bool> {
    // (Asked in every build, so the text is not taken apart for it.)
    let after = |line: &'static str| line.strip_prefix("--")?.strip_prefix(name)?.strip_prefix(' ').filter(|value| !value.starts_with('|'));
    let (value, _) = OPTIONS.lines().filter_map(after).next()?.split_once(" | ")?;
    Some(value.ends_with("..."))
}

/// The option someone may have meant: one that differs in a letter or two, or that has the same words.
pub fn nearest(arg: &str) -> Option<&'static str> {
    let name = arg.split(['=', ':']).next().unwrap_or(arg);
    let names = written().map(|option| option.split([' ', '[']).next().unwrap_or(option));
    names.map(|known| (distance(name, known), known)).min().filter(|&(d, known)| d <= 1 + known.len() / 8).map(|(_, known)| known)
}

/// How many letters have to be added, left out or replaced to get from one word to the other.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut before = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let next = (before + usize::from(x != *y)).min(row[j] + 1).min(row[j + 1] + 1);
            before = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_takes_a_value_is_what_the_text_says() {
        for option in written() {
            let (name, value) = option.split_once(' ').map_or((option, None), |(name, value)| (name, Some(value.ends_with("..."))));
            let first = written().find(|o| o.split(' ').next() == Some(name) && o.contains(' ')).map(|o| o.ends_with("..."));
            assert_eq!(takes_value(&name[2..]), first.or(value), "{option}");
        }
        assert_eq!(takes_value("minify"), None);
        assert_eq!(takes_value("outfi"), None);
        assert_eq!(takes_value(""), None);
    }

    #[test]
    fn a_typo_names_what_was_meant() {
        assert_eq!(nearest("--outfiel"), Some("--outfile"));
        assert_eq!(nearest("--externals=react"), Some("--external"));
        assert_eq!(nearest("--source-map"), Some("--sourcemap"));
        assert_eq!(nearest("--something-else"), None);
    }

    #[test]
    fn help_has_every_option_once() {
        let text = options(true);
        for option in written() {
            assert_eq!(text.matches(&format!("\n  {option}\n")).count(), 1, "{option}");
        }
        assert!(!options(false).contains("--ready-file FILE\n"));
        let long: Vec<&str> = text.lines().filter(|line| line.starts_with(' ') && line.chars().count() > COLUMNS).collect();
        assert!(long.is_empty(), "{long:?}");
    }
}
