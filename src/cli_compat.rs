//! esbuild's spellings of command line options, rewritten into the ones `rkp bundle` reads: `--outfile=FILE` for `--outfile FILE`,
//! `--external:NAME`, `--alias:NAME=PATH`, `--conditions=a,b`, `--main-fields=a,b`, `--platform=browser`, `--jsx=automatic`,
//! `--tree-shaking=false`, `--sources-content=false`, and the options that name a setting this program has no switch for (`--bundle`,
//! `--log-level=`, `--color=`, `--log-limit=`, `--charset=utf8`), which are accepted. See docs/esbuild-conformance.md for what each does.

/// Whether an option takes the next word as its value, whatever that looks like: what the list of options says, and the texts of `--banner` and `--footer`.
fn takes_next(name: &str) -> bool {
    matches!(name, "banner" | "footer") || crate::help::takes_value(name).is_some()
}

/// The arguments with esbuild's spellings turned into this program's, or what is wrong with one of them.
pub fn esbuild_spellings(args: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(args.len());
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            out.push(arg.clone());
            continue;
        }
        let Some(flag) = arg.strip_prefix("--") else {
            out.push(arg.clone());
            continue;
        };
        let (name, value) = match flag.find(['=', ':']) {
            Some(i) => (&flag[..i], Some((flag.as_bytes()[i] as char, &flag[i + 1..]))),
            None => (flag, None),
        };
        if value.is_none() && takes_next(name) {
            skip_next = true;
        }
        let Some((sep, value)) = value else {
            match name {
                "bundle" => {}
                _ => out.push(arg.clone()),
            }
            continue;
        };
        match (name, sep) {
            ("bundle", '=') => {
                if value != "true" {
                    return Err("--bundle=false: this program always bundles".to_string());
                }
            }
            ("external", _) => out.extend(["--external".to_string(), value.to_string()]),
            ("alias", ':') => out.extend(["--alias".to_string(), value.to_string()]),
            ("conditions", '=') => value.split(',').filter(|v| !v.is_empty()).for_each(|v| out.extend(["--condition".to_string(), v.to_string()])),
            ("main-fields", '=') => value.split(',').filter(|v| !v.is_empty()).for_each(|v| out.extend(["--main-field".to_string(), v.to_string()])),
            ("platform", '=') => match value {
                "browser" | "neutral" => out.push("--platform-browser".to_string()),
                "node" => {}
                other => return Err(format!("--platform is browser, node or neutral, not '{other}'")),
            },
            ("jsx", '=') => match value {
                "automatic" | "classic" | "preserve" => out.extend(["--jsx".to_string(), value.to_string()]),
                "transform" => out.extend(["--jsx".to_string(), "classic".to_string()]),
                other => return Err(format!("--jsx is automatic, transform, classic or preserve, not '{other}'")),
            },
            ("tree-shaking", '=') => match value {
                "true" => {}
                "false" => out.push("--no-treeshake".to_string()),
                other => return Err(format!("--tree-shaking is true or false, not '{other}'")),
            },
            ("sources-content", '=') => match value {
                "true" => {}
                "false" => out.push("--no-sources-content".to_string()),
                other => return Err(format!("--sources-content is true or false, not '{other}'")),
            },
            ("keep-names", '=') => out.push(if value == "false" { "--no-keep-names" } else { "--keep-names" }.to_string()),
            // The output keeps non-ASCII text as it is (esbuild's `utf8`) unless it is asked to escape it (`ascii`, esbuild's default).
            ("charset", '=') => match value {
                "utf8" => {}
                "ascii" => out.push(arg.clone()),
                other => return Err(format!("--charset is utf8 or ascii, not '{other}'")),
            },
            // Settings of how messages are shown: nothing in the output depends on them.
            ("log-level" | "color" | "log-limit", '=') => {}
            // The rest as the list of options has them: `--name=VALUE`, and `--name:VALUE` for what can be given more than once.
            (n, sep) if crate::help::takes_value(n).is_some_and(|many| many || sep == '=') => out.extend([format!("--{n}"), value.to_string()]),
            _ => out.push(arg.clone()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::esbuild_spellings;

    fn run(args: &[&str]) -> Result<Vec<String>, String> {
        esbuild_spellings(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn esbuild_spellings_become_ours() {
        assert_eq!(run(&["a.js", "--bundle", "--outfile=o.js", "--external:react", "--alias:x=./y", "--conditions=a,b", "--main-fields=module,main"]).unwrap(), ["a.js", "--outfile", "o.js", "--external", "react", "--alias", "x=./y", "--condition", "a", "--condition", "b", "--main-field", "module", "--main-field", "main"]);
        assert_eq!(run(&["--platform=browser", "--jsx=transform", "--tree-shaking=false", "--sources-content=false", "--log-level=silent"]).unwrap(), ["--platform-browser", "--jsx", "classic", "--no-treeshake", "--no-sources-content"]);
    }

    #[test]
    fn values_are_left_alone_and_joined_ones_split() {
        assert_eq!(run(&["--outfile", "--outdir=x", "--banner", "--outfile=y", "--define:A=1"]).unwrap(), ["--outfile", "--outdir=x", "--banner", "--outfile=y", "--define", "A=1"]);
        assert_eq!(run(&["--banner:js=--bundle", "--format=cjs"]).unwrap(), ["--banner:js=--bundle", "--format", "cjs"]);
        assert_eq!(run(&["--alias=a=b", "--condition:x", "--environment=ssr", "--environment:x"]).unwrap(), ["--alias", "a=b", "--condition", "x", "--environment", "ssr", "--environment:x"]);
    }

    #[test]
    fn a_setting_it_cannot_honor_is_an_error() {
        assert!(run(&["--jsx=odd"]).is_err());
        assert_eq!(run(&["--jsx=preserve"]).unwrap(), ["--jsx", "preserve"]);
        assert!(run(&["--platform=deno"]).is_err());
        assert!(run(&["--bundle=false"]).is_err());
        assert_eq!(run(&["--charset=ascii"]).unwrap(), ["--charset=ascii"]);
        assert!(run(&["--charset=latin1"]).is_err());
        assert!(run(&["--charset=utf8"]).unwrap().is_empty());
    }
}
