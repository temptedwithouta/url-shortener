mod cache;
mod security;
mod validation;

use crate::cache::CacheEntry;
use crate::security::{create_alias, create_delete_token, hash_delete_token};
use crate::validation::{is_valid_alias, parse_expires_at, parse_target_url};
use axum::http::HeaderMap;
use axum::routing::{delete, post};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{DateTime, Utc};
use moka::sync::Cache;
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use tokio::sync::RwLock;

#[derive(Deserialize)]
struct CreateUrlRequest {
    url: String,
    alias: Option<String>,
    expires_at: Option<String>,
}

#[derive(Serialize)]
struct CreateUrlResponse {
    short_url: String,
    delete_token: String,
}

struct AppState {
    cache: Cache<String, CacheEntry>,
    pool: PgPool,
    public_base_url: String,
    url_operations: RwLock<()>,
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    let database_url = std::env::var("DATABASE_URL").expect("DATABASE_URL belum disetel");
    let cache_ttl = std::env::var("CACHE_TTL")
        .expect("CACHE_TTL belum disetel")
        .parse::<u64>()
        .unwrap();
    let public_base_url = std::env::var("PUBLIC_BASE_URL").expect("PUBLIC_BASE_URL belum disetel");
    let bind_address =
        std::env::var("BIND_ADDRESS").unwrap_or_else(|_| String::from("http://127.0.0.1:3000"));

    let cache_ttl = Duration::from_secs(cache_ttl);

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("Gagal terhubung ke PostgreSQL");

    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("Gagal menjalankan migrasi database");

    let cache = Cache::builder()
        .max_capacity(10_000)
        .time_to_live(cache_ttl)
        .build();

    let app = build_app(Arc::new(AppState {
        cache,
        pool,
        public_base_url,
        url_operations: RwLock::new(()),
    }));

    let listener = tokio::net::TcpListener::bind(bind_address.as_str())
        .await
        .expect("Gagal membuka port aplikasi");

    println!("Server berjalan di {bind_address}");

    axum::serve(listener, app)
        .await
        .expect("Server gagal berjalan");
}

fn build_app(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/{alias}", get(show_alias))
        .route("/urls", post(create_url))
        .route("/urls/{alias}", delete(delete_url))
        .with_state(state)
}

async fn create_url(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CreateUrlRequest>,
) -> Response {
    let Some(target) = parse_target_url(&request.url) else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    if request
        .alias
        .as_deref()
        .is_some_and(|alias| !is_valid_alias(alias))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let expires_at = match request.expires_at.as_deref() {
        Some(value) => match parse_expires_at(value, Utc::now()) {
            Some(expires_at) => Some(expires_at),
            None => return StatusCode::BAD_REQUEST.into_response(),
        },
        None => None,
    };

    let token = match create_delete_token() {
        Ok(token) => token,
        Err(error) => {
            eprintln!("Gagal membuat token: {error}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };

    let token_hash = hash_delete_token(&token);

    for _ in 0..5 {
        let alias = match &request.alias {
            Some(alias) => alias.clone(),
            None => match create_alias() {
                Ok(alias) => alias,
                Err(error) => {
                    eprintln!("Gagal membuat alias: {error}");
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
            },
        };

        let result = sqlx::query(
            "INSERT INTO short_urls (alias, original_url, delete_token_hash, expires_at) VALUES ($1, $2, $3, $4)",
        )
            .bind(&alias)
            .bind(target.as_str())
            .bind(&token_hash)
            .bind(expires_at.as_ref())
            .execute(&state.pool)
            .await;

        match result {
            Ok(_) => {
                let short_url =
                    format!("{}/{}", state.public_base_url.trim_end_matches('/'), alias);

                return (
                    StatusCode::CREATED,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(CreateUrlResponse {
                        short_url,
                        delete_token: token,
                    }),
                )
                    .into_response();
            }
            Err(error) => {
                if error
                    .as_database_error()
                    .and_then(|db_error| db_error.code())
                    .as_deref()
                    == Some("23505")
                {
                    if request.alias.is_some() {
                        return StatusCode::CONFLICT.into_response();
                    }
                } else {
                    eprintln!("Gagal menyimpan URL: {error}");
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
            }
        }
    }

    eprintln!("Gagal membuat alias unik setelah 5 percobaan");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

async fn delete_url(
    State(state): State<Arc<AppState>>,
    Path(alias): Path<String>,
    headers: HeaderMap,
) -> Response {
    let token = match headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
    {
        Some(token) if !token.is_empty() => token,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };

    let _guard = state.url_operations.write().await;

    let stored_hash: Option<Vec<u8>> =
        match sqlx::query_scalar("SELECT delete_token_hash FROM short_urls WHERE alias = $1")
            .bind(&alias)
            .fetch_optional(&state.pool)
            .await
        {
            Ok(hash) => hash,
            Err(error) => {
                eprintln!("Gagal membaca hash token: {error}");
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
        };

    let candidate_hash = hash_delete_token(token);

    let authorized = match stored_hash {
        Some(hash) => bool::from(hash.as_slice().ct_eq(candidate_hash.as_slice())),
        None => false,
    };

    if !authorized {
        return StatusCode::NOT_FOUND.into_response();
    }

    let result = sqlx::query("DELETE FROM short_urls WHERE alias = $1")
        .bind(&alias)
        .execute(&state.pool)
        .await;

    state.cache.invalidate(&alias);

    match result {
        Ok(result) if result.rows_affected() == 1 => StatusCode::NO_CONTENT.into_response(),
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            eprintln!("Gagal menghapus URL: {error}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn find_url(
    pool: &PgPool,
    alias: &str,
) -> Result<Option<(String, Option<DateTime<Utc>>)>, sqlx::Error> {
    sqlx::query_as("select original_url, expires_at from short_urls where alias = $1 and (expires_at is null or expires_at > now())")
        .bind(alias)
        .fetch_optional(pool)
        .await
}

async fn resolve_url(state: &Arc<AppState>, alias: &str) -> Result<Option<String>, StatusCode> {
    if let Some(entry) = state.cache.get(alias) {
        let valid = entry.is_valid(Utc::now());

        if valid {
            println!("Cache hit: {alias}");
            return Ok(Some(entry.url));
        }

        state.cache.invalidate(alias);
    }

    println!("Cache miss: {alias}");

    let url = find_url(&state.pool, alias).await;

    match url {
        Ok(Some((url, expires_at))) => {
            println!("Masa berlaku: {expires_at:?}");
            state.cache.insert(
                alias.to_string(),
                CacheEntry {
                    url: url.clone(),
                    expires_at,
                },
            );
            Ok(Some(url))
        }
        Ok(None) => Ok(None),
        Err(error) => {
            eprintln!("Gagal membaca URL: {error}");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

async fn show_alias(State(state): State<Arc<AppState>>, Path(alias): Path<String>) -> Response {
    let _guard = state.url_operations.read().await;

    let url = resolve_url(&state, &alias).await;

    match url {
        Ok(Some(url)) => (
            StatusCode::FOUND,
            [
                (header::LOCATION, url),
                (header::CACHE_CONTROL, String::from("no-store")),
            ],
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(status) => status.into_response(),
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn test_state(pool: PgPool) -> Arc<AppState> {
        Arc::new(AppState {
            cache: Cache::builder()
                .max_capacity(100)
                .time_to_live(Duration::from_secs(300))
                .build(),
            pool,
            public_base_url: String::from("http://test.local"),
            url_operations: RwLock::new(()),
        })
    }

    #[sqlx::test]
    async fn create_redirect_delete_flow(pool: PgPool) {
        let app = build_app(test_state(pool));

        let create = Request::post("/urls")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"url":"https://example.com/a","alias":"flow"}"#,
            ))
            .unwrap();
        let response = app.clone().oneshot(create).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let token = json["delete_token"].as_str().unwrap().to_string();

        for _ in 0..2 {
            let request = Request::get("/flow").body(Body::empty()).unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::FOUND);
            assert_eq!(
                response.headers()[header::LOCATION],
                "https://example.com/a"
            );
        }

        let delete = Request::delete("/urls/flow")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(delete).await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);

        let request = Request::get("/flow").body(Body::empty()).unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn rejects_reserved_alias(pool: PgPool) {
        let app = build_app(test_state(pool));

        let request = Request::post("/urls")
            .header("content-type", "application/json")
            .body(Body::from(
                r#"{"url":"https://example.com/a","alias":"health"}"#,
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    async fn create_short_url(app: &Router, alias: &str) -> String {
        let body = format!(r#"{{"url":"https://example.com/a","alias":"{alias}"}}"#);
        let request = Request::post("/urls")
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        json["delete_token"].as_str().unwrap().to_string()
    }

    #[sqlx::test]
    async fn delete_waits_for_in_flight_redirect(pool: PgPool) {
        let state = test_state(pool);
        let app = build_app(state.clone());
        let token = create_short_url(&app, "wait").await;

        let redirect_guard = state.url_operations.read().await;

        let request = Request::delete("/urls/wait")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let mut delete = Box::pin(app.clone().oneshot(request));

        let early = tokio::time::timeout(Duration::from_millis(200), &mut delete).await;
        assert!(
            early.is_err(),
            "delete finished while a redirect was in flight"
        );

        drop(redirect_guard);

        let response = delete.await.unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }
}
