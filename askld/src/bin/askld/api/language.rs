//! `GET /v1/language` — the language as the editor loads it: the words of
//! the language with their kinds, and the highlighting grammar
//! ([`askld::language`]).  Read-only and the same for every caller: no
//! authentication, no parameters.

use actix_web::{get, HttpResponse};

#[get("/v1/language")]
pub async fn language() -> HttpResponse {
    HttpResponse::Ok()
        .content_type("application/json")
        .body(askld::language::document_json())
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{http::StatusCode, test, App};

    #[actix_web::test]
    async fn the_route_answers_the_document() {
        let app = test::init_service(App::new().service(language)).await;
        let response = test::call_service(
            &app,
            test::TestRequest::get().uri("/v1/language").to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("content-type").unwrap(),
            "application/json"
        );
        let body = test::read_body(response).await;
        assert_eq!(body, askld::language::document_json().as_bytes());
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(parsed["words"].is_array() && parsed["monarch"].is_object());
    }
}
