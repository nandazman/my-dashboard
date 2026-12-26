//! cargo run --example skills -- serve [port]
//! cargo run --example skills -- preview [home] [manifest]
//! cargo run --example skills -- apply|remove <home> <manifest>

use std::path::PathBuf;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("preview");
    if mode == "serve" {
        let port: u16 = args.get(1).map_or(Ok(4895), |p| p.parse())?;
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
        println!("http://127.0.0.1:{port}/api/skills");
        return Ok(axum::serve(listener, skills::router()).await?);
    }
    // apply and remove never guess which folders to change.
    if mode != "preview" && args.len() < 3 {
        return Err("usage: apply|remove <home> <manifest>".into());
    }
    let sync = skills::SkillSync {
        home: match args.get(1) {
            Some(home) => PathBuf::from(home),
            None => std::env::home_dir().ok_or("no home folder")?,
        },
        manifest: PathBuf::from(args.get(2).map_or("sync-links.json", String::as_str)),
    };
    let report = match mode {
        "preview" => sync.preview()?,
        "apply" => sync.apply()?,
        "remove" => {
            println!("removed {} links", sync.remove()?);
            return Ok(());
        }
        _ => return Err("use serve, preview, apply or remove".into()),
    };
    for (folder, count) in report.folders {
        println!("{folder}: {count} to link");
    }
    for copy in report.differs {
        println!("differs from Claude: {}", copy.display());
    }
    Ok(())
}
