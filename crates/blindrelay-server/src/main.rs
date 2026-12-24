//! `blindrelay`: the relay server. It runs behind a TLS proxy, forwards encrypted streams
//! between devices and daemons, and can serve the pages of several products, each on its own
//! host name.

use std::net::SocketAddr;

use anyhow::Context;
use clap::Parser;

mod pages;

#[derive(Parser)]
#[command(name = "blindrelay", version, about = "An end-to-end encrypted relay")]
struct Args {
    /// The address to listen on (plain WebSocket; TLS is the proxy's job).
    #[arg(long, default_value = "127.0.0.1:7373")]
    listen: String,
    /// A folder of static files: `<host>[/<path>]=<folder>`, `*` for any host. Repeat for more.
    #[arg(long, value_name = "WHERE=FOLDER")]
    site: Vec<pages::Mount>,
    /// The same for a single-page app: an unknown path gets its `index.html`.
    #[arg(long, value_name = "WHERE=FOLDER")]
    app: Vec<pages::Mount>,
    /// The relay is behind a reverse proxy: take a client's address from `X-Forwarded-For`.
    #[arg(long)]
    behind_proxy: bool,
    /// New device connections per IP per minute.
    #[arg(long, default_value_t = 60)]
    connects_per_minute: u32,
    /// Messages per second on one device channel.
    #[arg(long, default_value_t = 200)]
    messages_per_second: u32,
    /// Open device channels per daemon.
    #[arg(long, default_value_t = 64)]
    channels_per_daemon: usize,
    /// Daemons connected at the same time.
    #[arg(long, default_value_t = 10_000)]
    max_daemons: usize,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let args = Args::parse();
    let limits = blindrelay::server::Limits {
        connects_per_minute: args.connects_per_minute,
        messages_per_second: args.messages_per_second,
        channels_per_daemon: args.channels_per_daemon,
        max_daemons: args.max_daemons,
        behind_proxy: args.behind_proxy,
        ..Default::default()
    };
    let app = pages::add(
        blindrelay::server::router(blindrelay::server::Relay::new(limits)),
        &args.site,
        &args.app,
    );
    let listener = tokio::net::TcpListener::bind(&args.listen)
        .await
        .with_context(|| format!("cannot listen on {}", args.listen))?;
    tracing::info!("blindrelay listening on {}", listener.local_addr()?);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
