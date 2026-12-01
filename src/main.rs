use std::sync::Arc;

use anyhow::Context;
use axum_extra::extract::cookie::Key;
use finansy::{AppState, Config};
use sqlx::postgres::PgPoolOptions;

fn env(name: &str) -> anyhow::Result<String> {
    std::env::var(name).with_context(|| format!("falta la variable de entorno {name}"))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt::init();
    // reqwest usa rustls sin proveedor propio: se instala ring, el mismo que usa sqlx.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let key = Key::try_from(hex::decode(env("COOKIE_KEY")?)?.as_slice()).context("COOKIE_KEY debe tener al menos 64 bytes en hex")?;
    // En Vercel corren varias instancias a la vez y cada una abre su pool: allí conviene DB_MAX_CONNECTIONS=2.
    let max_connections = std::env::var("DB_MAX_CONNECTIONS").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let pool = PgPoolOptions::new()
        .max_connections(max_connections)
        .connect(&env("DATABASE_URL")?)
        .await
        .context("no se pudo conectar a Postgres")?;
    sqlx::migrate!().run(&pool).await.context("fallaron las migraciones")?;

    let config = Config {
        base_url: env("BASE_URL")?.trim_end_matches('/').to_string(),
        supabase_url: env("SUPABASE_URL")?.trim_end_matches('/').to_string(),
        supabase_key: env("SUPABASE_PUBLISHABLE_KEY")?,
        static_dir: std::env::var("STATIC_DIR").unwrap_or_else(|_| "static".to_string()),
    };
    let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build()?;
    let state = AppState { pool, config: Arc::new(config), key, http };

    let addr = format!("0.0.0.0:{}", std::env::var("PORT").unwrap_or_else(|_| "3000".to_string()));
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("FinanSY escuchando en {addr}");
    axum::serve(listener, finansy::app(state)).with_graceful_shutdown(shutdown_signal()).await?;
    Ok(())
}

/// Ctrl+C o SIGTERM (lo que mandan Podman y Vercel al apagar): termina las peticiones en curso antes de salir.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("apagando FinanSY");
}
