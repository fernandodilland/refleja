//! «Contestar sin cambios»: ETag + 304 para las lecturas JSON del panel (T96, mismo modelo que
//! sistema.fernandodilland `rust/crates/web/src/etag.rs`, docs/desarrollo/RED.md de ese repo).
//!
//! El panel `/plataforma` pide 6 rutas cada 2 s mientras está a la vista; casi siempre contestan lo mismo. Con esto
//! el navegador guarda la respuesta con su `ETag`, la siguiente vez manda `If-None-Match` y, si no cambió, recibe un
//! **304 sin cuerpo** y usa la que ya tenía.
//!
//! Solo para `GET /api/…` con 200 y `application/json`, que la ruta no haya marcado ya (`ETag` o `Cache-Control`
//! propios: los respeta, p. ej. un `no-store`), sin `Set-Cookie` y de tamaño conocido (≤ 8 MB). La etiqueta es el
//! SHA-256 del cuerpo (débil, `W/"…"`: Cloudflare la conserva al comprimir) y va con `Cache-Control: private,
//! no-cache`: el navegador siempre pregunta antes de usarla (nada se sirve viejo) y Cloudflare no la guarda.
//!
//! Seguridad: no cambia qué se manda a quién (la respuesta se calcula entera, con sus permisos, antes de compararla);
//! la etiqueta es un resumen del mismo cuerpo que ya recibe ese cliente. No es compresión: nada que ver con BREACH.
//! Va DENTRO de CORS (app.rs): el 304 también lleva `Access-Control-Allow-Origin`.

use axum::body::{Body, HttpBody};
use axum::extract::Request;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

/// Más grande que esto no se resume (se manda como siempre).
const MAX_CUERPO: u64 = 8 * 1024 * 1024;
const CACHE: &str = "private, no-cache";

/// La etiqueta de un cuerpo: `W/"<32 hex del SHA-256>"`.
pub fn etiqueta(cuerpo: &[u8]) -> String {
    let h = Sha256::digest(cuerpo);
    format!("W/\"{}\"", hex::encode(&h[..16]))
}

/// ¿El `If-None-Match` trae esta etiqueta? Comparación débil de HTTP (sin `W/`), lista con comas o `*`.
pub fn coincide(cabecera: Option<&str>, etiqueta: &str) -> bool {
    let Some(c) = cabecera.map(str::trim).filter(|c| !c.is_empty()) else {
        return false;
    };
    if c == "*" {
        return true;
    }
    let sin_w = |s: &str| s.trim().strip_prefix("W/").unwrap_or(s.trim()).to_string();
    let nuestra = sin_w(etiqueta);
    c.split(',').any(|p| sin_w(p) == nuestra)
}

fn aplica(metodo: &Method, ruta: &str, st: StatusCode, hs: &HeaderMap) -> bool {
    metodo == Method::GET
        && ruta.starts_with("/api/")
        && st == StatusCode::OK
        && hs
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.starts_with("application/json"))
        && !hs.contains_key(header::ETAG)
        && !hs.contains_key(header::CACHE_CONTROL)
        && !hs.contains_key(header::SET_COOKIE)
}

pub async fn etag_json(req: Request, next: Next) -> Response {
    let metodo = req.method().clone();
    let ruta = req.uri().path().to_string();
    let pide = req
        .headers()
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let r = next.run(req).await;
    if !aplica(&metodo, &ruta, r.status(), r.headers()) {
        return r;
    }
    let (mut partes, cuerpo) = r.into_parts();
    let tam = cuerpo.size_hint();
    if tam.upper() != Some(tam.lower()) || tam.lower() > MAX_CUERPO {
        return Response::from_parts(partes, cuerpo); // tamaño desconocido o muy grande: como siempre
    }
    let bytes = match axum::body::to_bytes(cuerpo, MAX_CUERPO as usize).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("etag: no se pudo leer el cuerpo de {ruta}: {e}");
            return (StatusCode::INTERNAL_SERVER_ERROR, "").into_response();
        }
    };
    let e = etiqueta(&bytes);
    let Ok(valor) = HeaderValue::from_str(&e) else {
        return Response::from_parts(partes, Body::from(bytes));
    };
    partes.headers.insert(header::ETAG, valor);
    partes
        .headers
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE));
    if coincide(pide.as_deref(), &e) {
        partes.status = StatusCode::NOT_MODIFIED;
        partes.headers.remove(header::CONTENT_TYPE);
        partes.headers.remove(header::CONTENT_LENGTH);
        return Response::from_parts(partes, Body::empty());
    }
    Response::from_parts(partes, Body::from(bytes))
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use axum::middleware::from_fn;
    use axum::routing::get;
    use axum::Router;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use tower::ServiceExt;

    #[test]
    fn la_etiqueta_y_su_comparacion() {
        let e = etiqueta(b"{\"a\":1}");
        assert!(e.starts_with("W/\"") && e.ends_with('"') && e.len() == 36);
        assert_eq!(e, etiqueta(b"{\"a\":1}"));
        assert_ne!(e, etiqueta(b"{\"a\":2}"));
        let fuerte = e.trim_start_matches("W/");
        assert!(coincide(Some(&e), &e));
        assert!(coincide(Some(fuerte), &e)); // un proxy pudo quitarle la W/
        assert!(coincide(Some(&format!("\"otra\", {e}")), &e));
        assert!(coincide(Some("*"), &e));
        assert!(!coincide(Some("\"otra\""), &e));
        assert!(!coincide(Some(""), &e));
        assert!(!coincide(None, &e));
    }

    fn app(n: Arc<AtomicU64>) -> Router {
        Router::new()
            .route(
                "/api/platform/x",
                get(|| async { axum::Json(json!({"hola": "mundo"})) }),
            )
            .route(
                "/api/platform/cambia",
                get(move || {
                    let v = n.load(Ordering::SeqCst);
                    async move { axum::Json(json!({ "n": v })) }
                }),
            )
            .route(
                "/api/platform/propia",
                get(|| async {
                    (
                        [(header::CACHE_CONTROL, "no-store")],
                        axum::Json(json!({"a": 1})),
                    )
                }),
            )
            .route(
                "/api/auth/cookie",
                get(|| async {
                    (
                        [(header::SET_COOKIE, "rt=x; HttpOnly")],
                        axum::Json(json!({"a": 1})),
                    )
                }),
            )
            .route("/api/texto", get(|| async { "hola" }))
            .route(
                "/api/falla",
                get(|| async { (StatusCode::NOT_FOUND, axum::Json(json!({"detail": "no"}))) }),
            )
            .route("/fuera", get(|| async { axum::Json(json!({"a": 1})) }))
            .layer(from_fn(etag_json))
    }

    async fn pedir(app: &Router, ruta: &str, inm: Option<&str>) -> Response {
        let mut b = Request::builder().uri(ruta);
        if let Some(v) = inm {
            b = b.header(header::IF_NONE_MATCH, v);
        }
        app.clone()
            .oneshot(b.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    async fn cuerpo(r: Response) -> Vec<u8> {
        axum::body::to_bytes(r.into_body(), 1024)
            .await
            .unwrap()
            .to_vec()
    }

    #[tokio::test]
    async fn igual_que_antes_da_304_sin_cuerpo() {
        let a = app(Arc::default());
        let r = pedir(&a, "/api/platform/x", None).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers()[header::CACHE_CONTROL], CACHE);
        let e = r.headers()[header::ETAG].to_str().unwrap().to_string();
        assert_eq!(cuerpo(r).await, b"{\"hola\":\"mundo\"}");

        let r = pedir(&a, "/api/platform/x", Some(&e)).await;
        assert_eq!(r.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(r.headers()[header::ETAG].to_str().unwrap(), e);
        assert!(!r.headers().contains_key(header::CONTENT_TYPE));
        assert!(cuerpo(r).await.is_empty());
    }

    #[tokio::test]
    async fn si_cambio_manda_todo_con_la_etiqueta_nueva() {
        let n = Arc::new(AtomicU64::new(1));
        let a = app(n.clone());
        let r = pedir(&a, "/api/platform/cambia", None).await;
        let e1 = r.headers()[header::ETAG].to_str().unwrap().to_string();
        assert_eq!(
            pedir(&a, "/api/platform/cambia", Some(&e1)).await.status(),
            StatusCode::NOT_MODIFIED
        );
        n.store(2, Ordering::SeqCst);
        let r = pedir(&a, "/api/platform/cambia", Some(&e1)).await;
        assert_eq!(r.status(), StatusCode::OK);
        let e2 = r.headers()[header::ETAG].to_str().unwrap().to_string();
        assert_ne!(e1, e2);
        assert_eq!(cuerpo(r).await, b"{\"n\":2}");
    }

    #[tokio::test]
    async fn lo_demas_no_se_toca() {
        let a = app(Arc::default());
        for ruta in [
            "/api/platform/propia",
            "/api/auth/cookie",
            "/api/texto",
            "/api/falla",
            "/fuera",
        ] {
            let r = pedir(&a, ruta, Some("*")).await;
            assert_ne!(r.status(), StatusCode::NOT_MODIFIED, "{ruta}");
            assert!(!r.headers().contains_key(header::ETAG), "{ruta}");
        }
        let r = pedir(&a, "/api/platform/propia", None).await;
        assert_eq!(r.headers()[header::CACHE_CONTROL], "no-store");
        let r = pedir(&a, "/api/auth/cookie", None).await;
        assert!(!r.headers().contains_key(header::CACHE_CONTROL));
        assert!(r.headers().contains_key(header::SET_COOKIE));
    }
}
