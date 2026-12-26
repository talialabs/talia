use std::sync::Arc;

use talia_app::Feature;
use talia_service::Serves;

/// Every feature crate, one line each: `Box::new(talia_x::X)`. The order is the
/// order of the start hooks within a phase; stop hooks run in reverse, so
/// whoever runs turns comes after the sessions they run in.
///
/// `private_network_only` is `--lan`: the config then offers no address of a
/// cloud machine's private network. `serves`: the server is the user's service,
/// which can update itself.
pub fn features(private_network_only: bool, serves: Serves) -> Vec<Box<dyn Feature>> {
    vec![
        // The first to start and the last to stop: it holds the agents of all others.
        Box::new(talia_agent_scope::AgentScopeFeature),
        Box::new(talia_auth::AuthFeature::default()),
        Box::new(talia_settings::Settings),
        Box::new(talia_secrets::SecretsFeature::default()),
        Box::new(talia_fold::Fold),
        Box::new(talia_log::LogFeature),
        // Stops after the sessions, whose agents it records.
        Box::new(talia_provider_logs::ProviderLogsFeature),
        Box::new(talia_reads::ReadsFeature),
        Box::new(talia_projects::ProjectsFeature),
        Box::new(talia_import::ImportFeature),
        Box::new(talia_claude::ClaudeFeature),
        Box::new(talia_codex::CodexFeature),
        Box::new(talia_antigravity::AntigravityFeature),
        Box::new(talia_opencode::OpenCodeFeature),
        Box::new(talia_muse::MuseFeature),
        Box::new(talia_pi::PiFeature),
        Box::new(talia_acp_registry::AcpRegistryFeature),
        Box::new(talia_kiro::KiroFeature),
        Box::new(talia_fx::FxFeature),
        // `PATH` read again for the two methods that rescan.
        Box::new(crate::path_reread::LoginPathFeature),
        Box::new(talia_providers::ProvidersFeature),
        // What `/mcp` lets clients outside a thread follow.
        Box::new(talia_milestones::MilestonesFeature),
        // Its credentials end after the sessions that hold them.
        Box::new(talia_mcp::McpFeature::default()),
        Box::new(talia_mcp::McpSignInFeature::default()),
        Box::new(talia_mcp::AgentToolsFeature),
        Box::new(talia_mcp::WidgetToolsFeature::default()),
        Box::new(talia_sessions::SessionsFeature),
        Box::new(talia_sign_ins::SignInsFeature),
        Box::new(talia_install::InstallFeature),
        // Its start hook must have run when the recovery starts turns again.
        Box::new(talia_launch_slots::LaunchSlotsFeature),
        // Ends what is still open once the features below have stopped.
        Box::new(talia_recovery::RecoveryFeature),
        Box::new(talia_session_effects::SessionEffects),
        Box::new(talia_checkpoints::CheckpointsFeature),
        Box::new(talia_run::RunFeature),
        Box::new(talia_turn_start::TurnStartFeature),
        Box::new(talia_cmd_thread::CmdThread),
        Box::new(talia_cmd_message::CmdMessage),
        Box::new(talia_cmd_control::CmdControl),
        Box::new(talia_cmd_fork::CmdFork),
        Box::new(talia_cmd_queue::CmdQueue),
        Box::new(talia_cmd_delegation::CmdDelegation),
        // Stop hooks run in reverse: effect workers end before the sessions they use.
        Box::new(talia_engine::EngineFeature),
        // Its preparations dispatch, so it ends before the engine does.
        Box::new(talia_launch::LaunchFeature),
        Box::new(talia_web::IntakeFeature),
        // Its runs dispatch and launch, so it ends before those do.
        Box::new(talia_schedules::SchedulesFeature::default()),
        Box::new(talia_shell::ShellFeature),
        Box::new(talia_search::SearchFeature),
        Box::new(talia_thread_stream::ThreadStreamFeature),
        Box::new(talia_web::WebFeature::new()),
        Box::new(talia_config::ConfigFeature::new().private_network_only(private_network_only)),
        Box::new(talia_files::FilesFeature),
        Box::new(talia_editors::EditorsFeature::default()),
        Box::new(talia_vcs::VcsFeature::default()),
        Box::new(talia_terminal::TerminalFeature::default()),
        Box::new(talia_git_actions::GitActionsFeature::default()),
        Box::new(talia_pull_requests::PullRequestsFeature::default()),
        Box::new(talia_issues::IssuesFeature),
        Box::new(talia_settlement::SettlementFeature),
        Box::new(talia_peers::PeersFeature::default()),
        Box::new(talia_handoff::HandoffFeature),
        Box::new(talia_feedback::FeedbackFeature::default()),
        Box::new(talia_report_names::ReportNamesFeature),
        Box::new(talia_report_sender::ReportSenderFeature),
        Box::new(talia_storage::StorageFeature::from_environment()),
        Box::new(talia_usage::UsageFeature::default()),
        Box::new(talia_limit_sources::LimitSourcesFeature),
        Box::new(talia_host::HostFeature::default()),
        Box::new(talia_telemetry::TelemetryFeature::default()),
        Box::new(talia_themes::ThemesFeature),
        Box::new(talia_workflows::WorkflowsFeature),
        Box::new(talia_devices::DeviceFeature::default()),
        Box::new(talia_pages::PagesFeature::default()),
        Box::new(talia_preview::PreviewFeature::default()),
        Box::new(talia_speech::SpeechFeature::default()),
        Box::new(talia_widgets::WidgetsFeature),
        Box::new(talia_triage::TriageFeature::default()),
        Box::new(talia_tunnel::TunnelFeature::default()),
        // Its tunnel is held open by the one above.
        Box::new(talia_connect::ConnectFeature::default().naming(Arc::new(crate::hints::put))),
        Box::new(talia_notices::NoticesFeature::default()),
        Box::new(talia_guest::GuestFeature::default()),
        Box::new(crate::service::self_update(serves)),
        // Only for methods none of the others has; the log names each one used.
        Box::new(talia_placeholders::PlaceholdersFeature),
    ]
}
