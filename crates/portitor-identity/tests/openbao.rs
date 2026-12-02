// SPDX-FileCopyrightText: Portitor contributors
//
// SPDX-License-Identifier: Apache-2.0

//! The identity with its key in `OpenBao` (ADR 0033), on a fake
//! `OpenBao` (`portitor_runtime::testing::openbao`): the DID document
//! lists every live version, a new version signs only after the delay,
//! two replicas accept each other's tokens across a rotation, and an
//! `OpenBao` that does not answer makes the routes answer 503 and the
//! readiness check fail.
#![allow(clippy::unwrap_used, missing_docs)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::{HOLDER, MEMBERSHIP_SCOPE, VERIFIER, World, call, config, scope_query};
use portitor_dcp::{DidDocument, Jws};
use portitor_runtime::did_document::key_id;
use portitor_runtime::signer::openbao::{KEY_LIST_CACHE, OpenBaoSigner};
use portitor_runtime::testing::TempDir;
use portitor_runtime::testing::openbao::FakeOpenBao;

const TOKEN: &str = "test-only-openbao-token";

/// An identity (one replica) whose key is in `fake`.
async fn replica(fake: &FakeOpenBao, dir: &TempDir) -> World {
    let token_file = dir.write("token", TOKEN);
    let signer = OpenBaoSigner::new(HOLDER, fake.settings(&token_file), Vec::new(), true).unwrap();
    World::try_with_signer(&config(), Arc::new(signer), None)
        .await
        .unwrap()
}

async fn did_document(world: &World) -> (StatusCode, serde_json::Value) {
    call(
        &world.app,
        Request::get("/.well-known/did.json")
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

/// The `kid` of the ID token our STS signs.
async fn sts_kid(world: &World) -> String {
    let (status, answer) = world.sts_token(VERIFIER, None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let token = answer["access_token"].as_str().unwrap();
    Jws::parse(token).unwrap().kid().unwrap().to_owned()
}

#[tokio::test]
async fn a_rotation_is_listed_at_once_and_signs_after_the_delay_on_every_replica() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("identity-openbao");
    let first = fake.public_key(1);
    // rotated 10 seconds ago: the delay (300 s) is not over
    let second = fake.rotate(10);
    let old_replica = replica(&fake, &dir).await;

    let (status, document) = did_document(&old_replica).await;
    assert_eq!(status, StatusCode::OK);
    let document: DidDocument = serde_json::from_value(document).unwrap();
    let listed: Vec<_> = document
        .verification_method
        .iter()
        .map(|method| method.id.clone())
        .collect();
    assert_eq!(
        listed,
        vec![key_id(HOLDER, &second), key_id(HOLDER, &first)]
    );
    assert_eq!(sts_kid(&old_replica).await, key_id(HOLDER, &first));
    // an access token the old version signed, given to a verifier
    let (status, answer) = old_replica
        .sts_token(VERIFIER, Some(MEMBERSHIP_SCOPE))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let access_token = World::access_token_of(&answer);

    // the delay is over: a replica that reads OpenBao now signs with the
    // new version, and still accepts what the old one signed
    fake.set_age(2, 300);
    let new_replica = replica(&fake, &dir).await;
    assert_eq!(sts_kid(&new_replica).await, key_id(HOLDER, &second));
    let id_token = new_replica.verifier.id_token(HOLDER, Some(&access_token));
    let (status, answer) = call(
        &new_replica.app,
        common::post_json(
            "/cs/presentations/query",
            Some(&id_token),
            &scope_query(&[MEMBERSHIP_SCOPE]),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    // the old replica, which still reuses the versions it read before,
    // accepts what the new version signed: it lists it
    let (status, answer) = new_replica
        .sts_token(VERIFIER, Some(MEMBERSHIP_SCOPE))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let new_access_token = World::access_token_of(&answer);
    let id_token = old_replica
        .verifier
        .id_token(HOLDER, Some(&new_access_token));
    let (status, answer) = call(
        &old_replica.app,
        common::post_json(
            "/cs/presentations/query",
            Some(&id_token),
            &scope_query(&[MEMBERSHIP_SCOPE]),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    // and switches to the new version too, once it reads the versions
    // again (it reuses them for at most KEY_LIST_CACHE)
    tokio::time::sleep(KEY_LIST_CACHE + Duration::from_millis(200)).await;
    assert_eq!(sts_kid(&old_replica).await, key_id(HOLDER, &second));
}

#[tokio::test]
async fn openbao_down_answers_503_and_fails_the_readiness_check() {
    let fake = FakeOpenBao::start(TOKEN, 86_400).await;
    let dir = TempDir::new("identity-openbao-down");
    let world = replica(&fake, &dir).await;
    let readiness = portitor_runtime::health::key_signs(Arc::clone(world.identity.signer()));
    assert_eq!(readiness.check().await, Ok(()));

    // sealed; the adapter's list of versions expires after at most 5 s,
    // so a fresh replica shows it at once
    fake.set_sealed(true);
    let world = replica(&fake, &dir).await;
    let (status, _) = did_document(&world).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, answer) = world.sts_token(VERIFIER, None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    let readiness = portitor_runtime::health::key_signs(Arc::clone(world.identity.signer()));
    let reason = readiness.check().await.unwrap_err();
    assert!(reason.contains("not available"), "{reason}");

    fake.set_sealed(false);
    assert_eq!(readiness.check().await, Ok(()));
    let (status, _) = did_document(&world).await;
    assert_eq!(status, StatusCode::OK);
    assert!(world.identity.signer().keys().await.is_ok());
}
