use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=packaging/app.rc");
    println!("cargo:rerun-if-changed=packaging/mcp.rc");
    println!("cargo:rerun-if-changed=packaging/icons/icon.ico");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let major = env!("CARGO_PKG_VERSION_MAJOR");
        let minor = env!("CARGO_PKG_VERSION_MINOR");
        let patch = env!("CARGO_PKG_VERSION_PATCH");
        let version = env!("CARGO_PKG_VERSION");
        std::fs::write(
            out_dir.join("app-version.h"),
            format!(
                "#define ORBIT_VERSION {major},{minor},{patch},0\n#define ORBIT_FILE_VERSION \"{major}.{minor}.{patch}.0\"\n#define ORBIT_PRODUCT_VERSION \"{version}\"\n"
            ),
        )
        .expect("The Windows application version header must be written");
        for (resource, binary) in [
            ("packaging/app.rc", "orbit-app"),
            ("packaging/mcp.rc", "orbit-mcp"),
        ] {
            embed_resource::compile_for(
                resource,
                [binary],
                embed_resource::ParamsIncludeDirs([std::path::Path::new("packaging"), &out_dir]),
            )
            .manifest_required()
            .expect("The Windows application resources must be embedded");
        }
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    write_error_templates(&root, &out_dir);
    for file in [
        "Cargo.lock",
        "Cargo.toml",
        "crates/orbit-app/Cargo.toml",
        "crates/orbit-ui/Cargo.toml",
        "crates/orbit-host/Cargo.toml",
        "scripts/generate-rust-notices.mts",
        "crates/orbit-host/src/motion_background/PEEK-NOTICES.txt",
        "crates/orbit-host/src/motion_background/SIMPLEX-NOISE-LICENSE.txt",
        "docs/licenses/upstream-crate-notices.json",
        "crates/orbit-ui/assets/icons/LICENSE",
    ] {
        println!("cargo:rerun-if-changed={}", root.join(file).display());
    }
    let output = out_dir.join("dependency-notices.txt");
    let status = Command::new("node")
        .arg(root.join("scripts/generate-rust-notices.mts"))
        .arg("--out")
        .arg(&output)
        .arg("--json")
        .arg(output.with_extension("json"))
        .arg("--target")
        .arg(env::var("TARGET").unwrap())
        .current_dir(root)
        .status()
        .expect("Node.js is required to generate dependency notices");
    assert!(status.success(), "Dependency notice generation failed");
}

/// The string literals an error message can be made of, cut at their placeholders, for `src/error_reports.rs`.
/// Only builds that send error reports need them.
fn write_error_templates(root: &Path, out_dir: &Path) {
    println!("cargo:rerun-if-env-changed=PRESENTER_ORBIT_SENTRY_DSN");
    let mut templates = Vec::new();
    if env::var("PRESENTER_ORBIT_SENTRY_DSN").is_ok_and(|dsn| !dsn.trim().is_empty()) {
        for source in ["crates/orbit-host/src", "crates/orbit-app/src"] {
            let source = root.join(source);
            println!("cargo:rerun-if-changed={}", source.display());
            read_sources(&source, &mut templates);
        }
        templates.sort();
        templates.dedup();
    }
    let templates: String = templates
        .iter()
        .map(|parts| format!("&{parts:?},\n"))
        .collect();
    std::fs::write(
        out_dir.join("error-templates.rs"),
        format!("pub static TEMPLATES: &[&[&str]] = &[{templates}];"),
    )
    .expect("The error templates must be written");
}

fn read_sources(directory: &Path, templates: &mut Vec<Vec<String>>) {
    for entry in std::fs::read_dir(directory).expect("The source folder must be readable") {
        let path = entry.expect("The source folder must be readable").path();
        if path.is_dir() {
            read_sources(&path, templates);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(&path).expect("The source must be readable");
            let tokens = source
                .parse()
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            read_literals(tokens, templates);
        }
    }
}

fn read_literals(tokens: proc_macro2::TokenStream, templates: &mut Vec<Vec<String>>) {
    for token in tokens {
        match token {
            proc_macro2::TokenTree::Group(group) => read_literals(group.stream(), templates),
            proc_macro2::TokenTree::Literal(literal) => {
                if let syn::Lit::Str(text) = syn::Lit::new(literal) {
                    templates.extend(template(&text.value()));
                }
            }
            _ => {}
        }
    }
}

/// `"Port {port} failed"` becomes `["Port ", " failed"]`. Text too short to recognize a message by is left out.
fn template(text: &str) -> Option<Vec<String>> {
    if text.len() > 300 || text.contains('\n') {
        return None;
    }
    let mut parts = vec![String::new()];
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '{' | '}' if characters.peek() == Some(&character) => {
                characters.next();
                parts.last_mut()?.push(character);
            }
            '{' => {
                characters.by_ref().find(|character| *character == '}')?;
                parts.push(String::new());
            }
            character => parts.last_mut()?.push(character),
        }
    }
    let letters = parts
        .iter()
        .flat_map(|part| part.chars())
        .filter(|character| character.is_alphabetic())
        .count();
    (letters >= 6).then_some(parts)
}
