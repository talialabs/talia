// The few texts that patches/ add to upstream's app, in every language it has: upstream has no
// translations of them. In upstream's words, as its own are: rename.mjs puts our names in afterwards.
// translations.mjs files them, and stops when a language is missing here.
export const TEXTS = {
  // patches/05: /connect, when it is the desktop app that signs in.
  "Signing in the desktop app": {
    de: "Die Desktop-App wird angemeldet",
    es: "Iniciando sesión en la app de escritorio",
    fr: "Connexion de l’app desktop",
    ja: "デスクトップアプリにサインインしています",
    ko: "데스크톱 앱에 로그인하는 중",
    pl: "Logowanie w aplikacji desktopowej",
    "pt-BR": "Entrando no app para desktop",
    ru: "Вход в десктопное приложение",
    sv: "Loggar in i skrivbordsappen",
    zh: "正在登录桌面应用",
  },
  "Redirecting to authorize T3 Connect for the desktop app…": {
    de: "Weiterleitung zur Autorisierung von T3 Connect für die Desktop-App…",
    es: "Redirigiendo para autorizar T3 Connect para la app de escritorio…",
    fr: "Redirection pour autoriser T3 Connect pour l’app desktop…",
    ja: "デスクトップアプリ用の T3 Connect を承認するためにリダイレクトしています…",
    ko: "데스크톱 앱용 T3 Connect를 인증하도록 이동하는 중…",
    pl: "Przekierowanie, aby autoryzować T3 Connect dla aplikacji desktopowej…",
    "pt-BR": "Redirecionando para autorizar o T3 Connect no app para desktop…",
    ru: "Переход к авторизации T3 Connect для десктопного приложения…",
    sv: "Omdirigerar för att auktorisera T3 Connect för skrivbordsappen…",
    zh: "正在跳转，为桌面应用授权 T3 Connect…",
  },
  "Sign in to continue authorizing T3 Connect for the desktop app.": {
    de: "Melde dich an, um mit der Autorisierung von T3 Connect für die Desktop-App fortzufahren.",
    es: "Inicia sesión para seguir autorizando T3 Connect para la app de escritorio.",
    fr: "Connectez-vous pour continuer à autoriser T3 Connect pour l’app desktop.",
    ja: "デスクトップアプリ用の T3 Connect の承認を続けるには、サインインしてください。",
    ko: "데스크톱 앱용 T3 Connect 인증을 계속하려면 로그인하세요.",
    pl: "Zaloguj się, aby kontynuować autoryzację T3 Connect dla aplikacji desktopowej.",
    "pt-BR": "Entre para continuar autorizando o T3 Connect no app para desktop.",
    ru: "Войдите, чтобы продолжить авторизацию T3 Connect для десктопного приложения.",
    sv: "Logga in för att fortsätta auktorisera T3 Connect för skrivbordsappen.",
    zh: "请登录，以继续为桌面应用授权 T3 Connect。",
  },
};
