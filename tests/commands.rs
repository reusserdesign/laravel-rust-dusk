//! The routes and commands `DuskServiceProvider` adds.

mod support;

use std::sync::OnceLock;

use laravel::model::create;
use laravel::testing::prelude::*;

use crate::support::User;

/// A directory for the commands to write in, shared by the tests in this file.
fn base() -> &'static str {
    static BASE: OnceLock<String> = OnceLock::new();
    BASE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("laravel-rust-dusk-commands-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.display().to_string()
    })
}

fn app_in_temp() -> Application {
    support::create_in(base())
}

#[laravel::test(app = support::create)]
async fn the_user_route_reports_guests_as_an_empty_list(app: Application) {
    app.get("/_dusk/user").await.assert_ok().assert_json(json!([]));
    app.get("/_dusk/user/web").await.assert_ok().assert_json(json!([]));
}

#[laravel::test(app = support::create)]
async fn the_login_route_finds_users_by_id_or_email(app: Application) -> laravel::Result<()> {
    let user = create!(User {
        name: "Taylor",
        email: "taylor@laravel.com",
        password: "secret"
    })
    .await?;

    app.get(format!("/_dusk/login/{}", user.id)).await.assert_ok();
    app.get("/_dusk/login/taylor@laravel.com/web").await.assert_ok();
    app.get("/_dusk/login/404").await.assert_server_error();
    app.get("/_dusk/logout").await.assert_ok();

    Ok(())
}

#[laravel::test(app = app_in_temp)]
async fn generators_write_tests_pages_and_components(app: Application) {
    app.command("dusk:make LoginTest")
        .await
        .assert_successful()
        .assert_error_output_contains("created successfully");
    app.command("dusk:page Login").await.assert_successful();
    app.command("dusk:component DatePicker").await.assert_successful();
    app.command("dusk:page Admin/Users").await.assert_failed();

    let tests = std::path::Path::new(base()).join("tests/browser");
    assert!(tests.join("login_test.rs").is_file());
    assert!(
        std::fs::read_to_string(tests.join("main.rs"))
            .unwrap()
            .contains("mod login_test;")
    );
    assert!(
        std::fs::read_to_string(tests.join("pages/mod.rs"))
            .unwrap()
            .contains("pub use login::Login;")
    );
    assert!(tests.join("components/date_picker.rs").is_file());
}

#[laravel::test(app = app_in_temp)]
async fn purge_and_fails_run_without_a_previous_run(app: Application) {
    app.command("dusk:purge").await.assert_successful();
    app.command("dusk:fails").await.assert_successful();
}
