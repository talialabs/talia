// What may stay in the built page of upstream's names, each with why. All of it is names that the
// wire, the files on a machine, the browser's storage or the program itself know: changing one
// would break something, and none is shown as a name. check.mjs fails on anything else, and on an
// entry here that is no longer in the page.
//
// A name is looked at as the word it stands in (letters, digits and `_ . : @ / -`), or as the
// whole string it is. Nothing is allowed because it begins with something.

// A piece of text, exactly. The third part, when there is one, is the only file it may be in.
export const PHRASES = [
  ["[!T3-INSIGHT-", "a marker that agents write"],
  ["= T3;", "the name a workflow's script has the server's functions under"],
  ["T3 Code · …", "the name under which a linked machine is entered, at upstream and at talia alike"],
  ["(?:(?:t3|t3code)/(?=", "a pattern of the branch names that the server makes"],
  ["|t3-(?=", "a pattern of the branch names that the server makes"],
  ["^(?:t3[-/]", "a pattern of the branch names that the server makes"],
  ["|t3code(?:[-/]", "a pattern of the branch names that the server makes"],
  ["(^| )t3-(?=", "a pattern of the branch names that the server makes"],
  ["|t3|tema|", "an indicator's name in the grammar of a syntax highlighter"],
  ["Copyright (c) 2026 T3 Tools Inc.", "upstream's licence asks for its notice", /^LICENSE-upstream\.txt$/],
];

// In a sentence that shows the default branch prefix, in any language.
export const BRANCH_SENTENCE = { marks: "t3/add-search", words: ["t3", "t3/", "t3/add-search"] };

// The whole of a string, and only that.
export const WHOLE = {
  "a branch prefix, an owner and the desktop app's scheme, as the server knows them": [
    "t3", "t3code", "t3code:", "t3code-dev:",
  ],
  "upstream's address, to read the links to threads that were copied out of its app": [
    "https://app.t3.codes/threads/",
  ],
};

// A word, wherever it stands.
export const WORDS = {
  "addresses and claims on the wire": [
    "/.well-known/t3/environment", "/__t3code/channel", "/api/t3-connect/health",
    "/api/t3-connect/mint-credential", "urn:t3:params:oauth:token-type:environment-bootstrap",
    "t3_relay", "t3MintCredential", "x-t3-orchestration-protocol", "not_a_t3_environment",
    "t3-host-request-code-v1:",
  ],
  "kinds of client and installation, and the id of the account page": [
    "t3-web", "t3-mobile", "t3-launcher", "t3-connect",
  ],
  "the service's address for a paid plan, which is also where the machine limit comes from": [
    "/v1/client/t3chat-link", "/v1/client/t3chat-link-requests", "t3chat-link", "link-t3chat",
    "unlink-t3chat",
  ],
  "environment variables, which the machine's server reads and gives to a project's scripts": [
    "T3CODE_CLERK_JWT_TEMPLATE", "T3CODE_RELAY_URL", "T3_PROJECT_ROOT", "T3_WORKTREE_BASE",
    "T3_WORKTREE_BRANCH", "T3_WORKTREE_PROJECT_PATH", "T3_WORKTREE_REPOSITORIES",
    "T3_WORKTREE_ROOT",
  ],
  "the project file, which talia reads": ["t3.json", "https://talialabs.dev/schema/t3.json"],
  "the machine's own tool server, its tools and error codes, as agents and the server know them": [
    "t3-code", "t3-code-direct", "t3-code/", "t3_code", "t3_code_direct", "t3_context",
    "t3_environment_link", "t3_environment_links", "t3_mcp_server_update", "t3_pending_request",
    "t3_pending_request_", "t3_preview_close", "t3_queue_", "t3_theme_read", "t3_thread_fork",
    "t3_thread_handoff", "t3_thread_merge_back", "t3_thread_read", "t3_thread_send",
    "t3_thread_transfers", "t3_thread_wait", "t3_widget_set", "t3_workspace_missing",
    "t3_worktree_handoff", "t3code_no_provider", "unknown-t3",
  ],
  "links to threads and to what a message quotes, as they are stored in chats": [
    "t3-thread", "t3-thread://v", "t3-thread://v2/", "t3-context", "t3-context:",
    "t3-context://v1/", "t3-citation", "t3-citation:",
  ],
  "keys in the browser's storage, and names in traces": [
    "t3.backgroundActivity.clientId", "t3.issues.preferences", "t3.issues.savedViews",
    "t3.pullRequests.detail:", "t3.pullRequests.list:", "t3.pullRequests.listScope:",
    "t3.pullRequests.listScopes", "t3.pullRequests.preferences", "t3.pullRequests.recentDetails",
    "t3.pullRequests.savedViews", "t3.trace.routine", "t3:chatgpt-sharing-welcome:v1",
    "t3:default", "t3:guest-awaiting-rows", "t3:paste-as-text", "t3code.client.surface",
    "t3code.component", "t3code.diffFileTreeOpen", "t3code.diffHideTestFiles",
    "t3code.fileExplorerOpen", "t3code.fileExplorerWidth", "t3code.fileTreeExpandedDirectories",
    "t3code.hiddenNavigationEntries", "t3code.linkedPullRequestsSort",
    "t3code.pullRequestFileTreeOpen", "t3code.release.channel", "t3code.renderBrowserFile",
    "t3code.renderMarkdown", "t3code.renderMermaid", "t3code.renderTable",
    "t3code.resizeImageAttachments", "t3code.side-chat-unconfirmed-fork.",
    "t3code.timestamp_corrected", "t3code-pierre-file-icon-sprite", "t3code-web",
    "t3code:analytics-device-id", "t3code:boot-failed-at", "t3code:browser-favicons:v1",
    "t3code:browser-history:v1", "t3code:browser-traces:unsent", "t3code:chunk-load-reloaded",
    "t3code:client-settings:v1", "t3code:closed-views:v2", "t3code:cloud-auth",
    "t3code:composer-drafts:v1", "t3code:connect-devices-seen-through",
    "t3code:connect-onboarding-opt-out:v1", "t3code:connection-runtime",
    "t3code:default-appearance-applied:v1:", "t3code:default-theme-applied:v2:",
    "t3code:desktop-welcome-sign-in-skipped:v1", "t3code:diff-file-tree-width",
    "t3code:diff-panel-state:v1", "t3code:dismissed-app-modal-entries",
    "t3code:dismissed-manual-update", "t3code:environment-themes:v1",
    "t3code:fallback-notice-dismissed:", "t3code:focus-composer", "t3code:github-routing-changed",
    "t3code:github-routing:", "t3code:github-star-prompt:dismissed",
    "t3code:host-pressure-dismissals", "t3code:host-request-mute-until:",
    "t3code:issue-panel-width", "t3code:last-editor", "t3code:last-enabled-project-grouping-mode",
    "t3code:last-invoked-script-by-project", "t3code:last-used-project:v1",
    "t3code:local_storage_change", "t3code:permission-update:v1:", "t3code:preview-action",
    "t3code:preview-panel-width", "t3code:preview-panel-width:", "t3code:project-favicons",
    "t3code:prompt-link-opener", "t3code:prompt-stash:v1", "t3code:prompt-stash:v2",
    "t3code:pull-request-comment-filter:v1", "t3code:pull-request-panel-width",
    "t3code:pull-request-review-drafts:v1", "t3code:remote-open-hint-seen",
    "t3code:renderer-state:v3", "t3code:renderer-state:v4", "t3code:renderer-state:v5",
    "t3code:renderer-state:v6", "t3code:renderer-state:v7", "t3code:renderer-state:v8",
    "t3code:resume-compaction-dismissed:", "t3code:right-panel-state:v2",
    "t3code:sidebar:collapsed-groups", "t3code:sidebar:settled-expanded",
    "t3code:sidebar:snoozed-expanded", "t3code:sidebar:working-expanded",
    "t3code:snap-shot-setup-resume:v1", "t3code:terminal-state:v1", "t3code:theme",
    "t3code:theme-appearance-mode", "t3code:theme-follow-system", "t3code:theme-halves:v1",
    "t3code:themes:v1", "t3code:thread-details-expanded:v1:",
    "t3code:thread-details:collapsed-limits:", "t3code:thread-search-history:v1",
    "t3code:thread-triage-outbox", "t3code:typography-advanced", "t3code:ui-state:v1",
    "t3code:update-everything-result:v1", "t3code:usage-page-preferences:v1",
    "t3code:version-mismatch-dismissals:v1", "t3code:voice-audio-grant:v1",
    "t3code:voice-cleanup-grant:v1", "t3code:voice-raw-audio:v1", "t3code:voice-recordings",
    "t3code:welcome-import-selection:", "t3code:worktree-repository-choices:v1",
  ],
  "ids of colour themes, which settings store": [
    "t3-chat", "t3-chat-dark", "t3-grove", "t3-ocean", "t3-ember", "t3-iris", "t3-light",
    "t3-theme", "t3-color-scheme", "t3-syntax-",
  ],
  "names of styles, elements, events and data attributes": [
    "t3-acp-registry-icons-v1", "t3-assistant-citation", "t3-assistant-citation-comment",
    "t3-assistant-citation-pulse", "t3-connect-host-requests", "t3-contain-scroll",
    "t3-cut-line-note", "t3-draft-hero-transition", "t3-epub-narration-active",
    ".t3-epub-narration-active", "--t3-epub-anonymous-", "t3-epub-preview", "t3-file-find",
    "t3-file-find-active", "t3-fullscreen", "t3-ghostty-input", "t3-ghostty-line-", "t3-host-",
    "t3-markdown-inline-prefix", "t3-math-", "t3-mcp-app-document", "t3-mobile-composer",
    "t3-mobile-composer-new", "t3-mobile-composer-old", "t3-mobile-draft-headline",
    "t3-mobile-draft-headline-exit", "animation:t3-mobile-composer-new",
    "animation:t3-mobile-composer-old", "animation:t3-mobile-draft-headline-exit",
    "t3-pcm-capture", "t3-read-aloud-block", "t3-read-aloud-hover", "t3-read-aloud-word",
    "t3-thread-context-drop", "t3-thread-find", "t3-thread-find-active", "t3-thread-popout:",
    "t3-tree-icon-loading", "t3-tree-spin", "application/x-t3-context-fragment",
    "application/x-t3-project-folder", "application/x-t3code-composer-mention",
    "application/x-t3code-pull-request", "data-t3-context-fragment", "data-t3-raw-br-",
    /^t3-file-icon-[a-z]+(-[a-z]+)*$/,
  ],
  "names inside the program: functions, traces, ids of services and messages": [
    "clientRuntime.managedRelay.createT3ChatLinkRequest",
    "clientRuntime.managedRelay.getT3ChatLink", "clientRuntime.managedRelay.unlinkT3Chat",
    "clientRuntime.managedRelaySession.createT3ChatLinkRequest",
    "clientRuntime.managedRelaySession.unlinkT3Chat", "createT3ChatLinkRequest", "getT3ChatLink",
    "unlinkT3Chat", "managed-relay:t3chat-link:", "managed-relay:web:t3chat-link:null",
    "web:managed-relay:create-t3chat-link-request", "web:managed-relay:unlink-t3chat",
    "isLegacyT3ChatDark", "__t3DesktopPreviewRecordingCapture", "t3McpApp", "t3PostMessage",
    "window.t3PostMessage", "t3/contracts/RpcScopeAuthorization", "t3/file-preview/restore-scroll",
    "t3/notifications/file-preview-scroll", "t3/notifications/file-preview-scroll-restored",
    "t3/notifications/keydown", "t3/notifications/open-image", "t3/notifications/shortcuts",
    /^@t3tools\/(client-runtime|contracts|shared|web)(\/[A-Za-z]+)+$/,
  ],
  "the version of upstream's copy of a library, in the licence list": [/^\d+\.\d+\.\d+-t3\.\d+$/],
};

// May be there or not: letters that fell together.
export const CHANCE = [
  /-[\w-]{8}\.(?:m?js|css|png|wasm|zst)/g, // the hash in the name of a built file
  /[A-Za-z0-9+/]{60,}/g, // packed data
];
