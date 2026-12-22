//! A tool server saved in the settings with a secret: the Claude CLI is given
//! the value, and neither the client nor `settings.json` holds it.

use talia_contracts_rpc::ServerUpdateSettingsRpc;

use super::accounts::{config_folder, use_two_accounts};
use super::*;

const SECRET_VALUE: &str = "not-a-real-tracker-token";

#[tokio::test]
async fn its_secret_reaches_the_claude_cli_and_nothing_else() {
    let home = Home::new();
    use_two_accounts(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let patch = json!({"patch": {"mcpServers": {"tracker": {"transport": {
        "type": "http", "url": "https://mcp.example",
        "headers": [{"name": "Authorization", "value": SECRET_VALUE, "sensitive": true}],
    }}}}});
    let saved = path.client.call::<ServerUpdateSettingsRpc>(patch).await;
    let saved = saved.unwrap_or_else(|| panic!("{}", path.client.report));
    let saved = serde_json::to_string(&saved).expect("JSON");
    assert!(!saved.contains(SECRET_VALUE), "{saved}");
    let file = std::fs::read_to_string(home.state_dir().join("settings.json")).expect("a file");
    assert!(!file.contains(SECRET_VALUE), "{file}");

    path.create_project().await;
    path.create_on(THREAD, "claude_work").await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let run = path.say(THREAD, "hello", None, "start_immediately").await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let given = config_folder(&home, "work").join("mcp-servers.json");
    let given = std::fs::read_to_string(given).expect("the servers of the session");
    let given = talia_json::parse(&given).expect("JSON");
    assert_eq!(given["tracker"]["headers"]["Authorization"], SECRET_VALUE);
}
