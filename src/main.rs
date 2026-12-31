//! Usage: agent-dashboard-rs
//! Serves the dashboard (port: env PORT, default 4890) and owns the terminals that it starts.
//! `agent-dashboard-rs --link` prints a new login link for the server that already runs on that port.
//! `--remote-link`, `--remote-devices` and `--remote-revoke ID` are for devices that come in through `tailscale serve`.
//! `dash` (src/bin/dash.rs) is the other program: claude or opencode in your own terminal, owned by the server.

mod asks;
mod auth;
mod codex;
mod codex_history;
mod codex_refs;
#[cfg(windows)]
mod conpty;
mod files;
mod hidden;
mod history;
#[cfg(windows)]
mod job;
mod js;
mod layout;
mod live;
mod meter;
mod models;
mod open_session;
mod opencode;
mod opencode_events;
mod pick;
mod refs;
mod runs;
mod session;
mod stop;
mod tailscale;
mod terminals;
mod web;

use std::{
    io::{self, Write},
    sync::Arc,
    time::Duration,
};

use auth::{Access, Device, Remote};
use axum::{Router, middleware};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use terminals::Terminals;
use tokio::{net::TcpListener, sync::Semaphore, time::sleep};

// A client that is slow or gone, or many of them, cannot hold the server up.
const MAX_CONNECTIONS: usize = 64; // without the open terminals
const HEADER_TIME: Duration = Duration::from_secs(10);

/// Headers between `dash` and the server; also in src/bin/dash.rs.
pub const DASH_CODE: &str = "x-dash-code";
pub const DASH_PROOF: &str = "x-dash-proof";

type Error = Box<dyn std::error::Error + Send + Sync>;

fn main() -> Result<(), Error> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => serve(),
        ["--link"] => {
            println!("{}", Access::load(port()?)?.link()?);
            Ok(())
        }
        ["--remote-link"] => {
            let remote = Remote::from_env()?.ok_or("Remote access is off, see README.md.")?;
            println!("{}", Access::load(port()?)?.remote_link(&remote)?);
            Ok(())
        }
        ["--remote-devices"] => {
            for (device, made, about) in Device::all()? {
                println!("{}  {}  {about}", device.id, js::iso(js::ms(made)));
            }
            Ok(())
        }
        ["--remote-revoke", id] => {
            Device::revoke(id)?;
            println!("Revoked. Its open connections end within a second.");
            Ok(())
        }
        // The server starts itself like this, see pick.rs. Code 1 would mean Cancel.
        #[cfg(windows)]
        [pick::FLAG] => pick::show().inspect_err(|e| {
            eprintln!("{e}");
            std::process::exit(2);
        }),
        _ => Err("usage: agent-dashboard-rs [--link | --remote-link | --remote-devices | --remote-revoke ID]".into()),
    }
}

fn port() -> Result<u16, Error> {
    Ok(match std::env::var("PORT") {
        Ok(p) => p.parse()?,
        Err(_) => 4890,
    })
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn new_token() -> Result<String, Error> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw)?;
    Ok(hex(&raw))
}

#[tokio::main(worker_threads = 2)]
async fn serve() -> Result<(), Error> {
    let listener = TcpListener::bind(("127.0.0.1", port()?)).await?;
    let port = listener.local_addr()?.port();
    #[cfg(windows)]
    {
        job::kill_children_on_exit()?;
        hear_ctrl_c();
    }

    let access = Arc::new(Access::load(port)?);
    let token = new_token()?;
    let terminals = Arc::new(Terminals::new(token.clone(), port, access.clone()));
    // Not println!: it panics if whatever started the server has closed its output.
    let _ = writeln!(
        io::stdout(),
        "http://127.0.0.1:{port}/
First time in this browser? Open this link. It works once, for 10 minutes:
{}
For a new link: agent-dashboard-rs --link",
        access.link()?
    );

    let remote = Remote::from_env().unwrap_or_else(|e| {
        let _ = writeln!(io::stderr(), "Remote access is off: {e}.");
        None
    });
    let (sessions, router) = web::router(token, terminals.clone());
    let seen = Arc::new(tailscale::Seen::default());
    let own = new_token()?;
    let tailscale = tailscale::router(own, port, access.clone(), remote.clone(), seen.clone());
    let router = router
        .merge(tailscale)
        .merge(skills::router())
        .merge(terminals::router(terminals.clone()))
        .layer(middleware::from_fn_with_state(
            Arc::new(web::Gate {
                port,
                access,
                remote,
                seen,
            }),
            web::guard,
        ));
    tokio::select! {
        _ = async {
            // Until this is done, clients wait.
            sessions.reopen().await;
            tokio::select! {
                _ = accept(listener, router) => {}
                _ = terminals.keep_saved() => {}
            }
        } => {}
        result = stop_requested() => {
            result?;
            terminals.close().await;
        }
    }
    Ok(())
}

/// axum::serve has no limits.
async fn accept(listener: TcpListener, router: Router) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        // At the limit, new clients wait.
        let Ok(slot) = slots.clone().acquire_owned().await else {
            return;
        };
        let Ok((stream, _)) = listener.accept().await else {
            sleep(Duration::from_millis(100)).await;
            continue;
        };
        let service = TowerToHyperService::new(router.clone());
        tokio::spawn(async move {
            let _slot = slot;
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_TIME)
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades()
                .await;
        });
    }
}

/// A program that is started in the background can be set to ignore Ctrl+C, and its children inherit that.
/// In the terminals here Ctrl+C has to work.
#[cfg(windows)]
fn hear_ctrl_c() {
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    // SAFETY: without a handler this only sets that flag.
    unsafe { SetConsoleCtrlHandler(None, 0) };
}

/// Ctrl+C, Ctrl+Break or closing the console window.
#[cfg(windows)]
async fn stop_requested() -> std::io::Result<()> {
    use tokio::signal::windows::{ctrl_break, ctrl_c, ctrl_close};
    let (mut c, mut brk, mut close) = (ctrl_c()?, ctrl_break()?, ctrl_close()?);
    tokio::select! {
        _ = c.recv() => {}
        _ = brk.recv() => {}
        _ = close.recv() => {}
    }
    Ok(())
}

#[cfg(unix)]
async fn stop_requested() -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
        _ = hangup.recv() => Ok(()),
    }
}
