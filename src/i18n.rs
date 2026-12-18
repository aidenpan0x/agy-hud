use serde::{Deserialize, Serialize};

/// Supported HUD label languages, aligned 1:1 with `claude-hud`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh")]
    Zh,
    #[serde(rename = "zh-Hans")]
    ZhHans,
    #[serde(rename = "zh-Hant")]
    ZhHant,
    #[serde(rename = "zh-TW")]
    ZhTw,
    #[serde(rename = "pt-BR")]
    PtBr,
}

impl Language {
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "en" => Some(Self::En),
            "zh" => Some(Self::Zh),
            "zh-Hans" => Some(Self::ZhHans),
            "zh-Hant" => Some(Self::ZhHant),
            "zh-TW" => Some(Self::ZhTw),
            "pt-BR" => Some(Self::PtBr),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Zh => "zh",
            Self::ZhHans => "zh-Hans",
            Self::ZhHant => "zh-Hant",
            Self::ZhTw => "zh-TW",
            Self::PtBr => "pt-BR",
        }
    }

    /// True when East Asian Ambiguous width characters render 2 cells wide.
    pub fn is_cjk(self) -> bool {
        matches!(self, Self::Zh | Self::ZhHans | Self::ZhHant | Self::ZhTw)
    }
}

/// Message keys matching `claude-hud/src/i18n/types.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKey {
    LabelContext,
    LabelUsage,
    LabelWeekly,
    LabelApproxRam,
    LabelPromptCache,
    LabelCacheHitRate,
    LabelRules,
    LabelHooks,
    LabelCost,
    LabelToday,
    LabelWeek,
    LabelTokens,
    LabelLastTurn,
    LabelSessionStarted,
    LabelLastReply,
    LabelAdvisor,
    LabelCompactions,
    LabelAgents,
    LabelWorkflows,
    StatusLimitReached,
    StatusAllTodosComplete,
    StatusExpired,
    FormatResets,
    FormatResetsIn,
    FormatAbsoluteTime,
    FormatUntilTime,
    FormatIn,
    FormatCache,
    FormatOut,
    FormatTok,
    FormatTokPerSec,
    FormatJustNow,
    FormatRelativeTime,
    FormatElapsed,
    InitInitializing,
    InitMacosNote,
}

/// Look up a static translated label for the given language and message key.
pub fn t(lang: Language, key: MessageKey) -> &'static str {
    match lang {
        Language::En => en_msg(key),
        Language::Zh | Language::ZhHans => zh_hans_msg(key),
        Language::ZhHant | Language::ZhTw => zh_hant_msg(key),
        Language::PtBr => pt_br_msg(key),
    }
}

/// Interpolate `{name}` placeholders in a translated pattern.
pub fn interpolate(pattern: &str, pairs: &[(&str, &str)]) -> String {
    let mut out = pattern.to_owned();
    for (k, v) in pairs {
        let token = format!("{{{k}}}");
        out = out.replace(&token, v);
    }
    out
}

fn en_msg(key: MessageKey) -> &'static str {
    match key {
        MessageKey::LabelContext => "Context",
        MessageKey::LabelUsage => "Usage",
        MessageKey::LabelWeekly => "Weekly",
        MessageKey::LabelApproxRam => "Approx RAM",
        MessageKey::LabelPromptCache => "Cache",
        MessageKey::LabelCacheHitRate => "Cache hit",
        MessageKey::LabelRules => "rules",
        MessageKey::LabelHooks => "hooks",
        MessageKey::LabelCost => "Cost",
        MessageKey::LabelToday => "Today",
        MessageKey::LabelWeek => "Week",
        MessageKey::LabelTokens => "Tokens",
        MessageKey::LabelLastTurn => "Last turn",
        MessageKey::LabelSessionStarted => "Started",
        MessageKey::LabelLastReply => "Last reply",
        MessageKey::LabelAdvisor => "Advisor",
        MessageKey::LabelCompactions => "Compactions",
        MessageKey::LabelAgents => "Agents",
        MessageKey::LabelWorkflows => "Workflows",
        MessageKey::StatusLimitReached => "Limit reached",
        MessageKey::StatusAllTodosComplete => "All todos complete",
        MessageKey::StatusExpired => "expired",
        MessageKey::FormatResets => "resets",
        MessageKey::FormatResetsIn => "resets in",
        MessageKey::FormatAbsoluteTime => "at {time}",
        MessageKey::FormatUntilTime => "until {time}",
        MessageKey::FormatIn => "in",
        MessageKey::FormatCache => "cache",
        MessageKey::FormatOut => "out",
        MessageKey::FormatTok => "tok",
        MessageKey::FormatTokPerSec => "tok/s",
        MessageKey::FormatJustNow => "just now",
        MessageKey::FormatRelativeTime => "{value} ago",
        MessageKey::FormatElapsed => "{value}% elapsed",
        MessageKey::InitInitializing => "[agy-hud] Initializing...",
        MessageKey::InitMacosNote => {
            "[agy-hud] Note: Run /statusline or start a new agy session if the HUD has not refreshed yet."
        }
    }
}

fn zh_hans_msg(key: MessageKey) -> &'static str {
    match key {
        MessageKey::LabelContext => "上下文",
        MessageKey::LabelUsage => "用量",
        MessageKey::LabelWeekly => "本周",
        MessageKey::LabelApproxRam => "内存",
        MessageKey::LabelPromptCache => "缓存",
        MessageKey::LabelCacheHitRate => "缓存命中",
        MessageKey::LabelRules => "规则",
        MessageKey::LabelHooks => "钩子",
        MessageKey::LabelCost => "费用",
        MessageKey::LabelToday => "今日",
        MessageKey::LabelWeek => "本周",
        MessageKey::LabelTokens => "词元",
        MessageKey::LabelLastTurn => "上一轮",
        MessageKey::LabelSessionStarted => "开始",
        MessageKey::LabelLastReply => "上次回复",
        MessageKey::LabelAdvisor => "顾问",
        MessageKey::LabelCompactions => "压缩次数",
        MessageKey::LabelAgents => "代理",
        MessageKey::LabelWorkflows => "工作流",
        MessageKey::StatusLimitReached => "已达上限",
        MessageKey::StatusAllTodosComplete => "全部完成",
        MessageKey::StatusExpired => "已过期",
        MessageKey::FormatResets => "重置于",
        MessageKey::FormatResetsIn => "重置剩余",
        MessageKey::FormatAbsoluteTime => "{time}",
        MessageKey::FormatUntilTime => "至 {time}",
        MessageKey::FormatIn => "输入",
        MessageKey::FormatCache => "缓存",
        MessageKey::FormatOut => "输出",
        MessageKey::FormatTok => "词元",
        MessageKey::FormatTokPerSec => "tok/s",
        MessageKey::FormatJustNow => "刚刚",
        MessageKey::FormatRelativeTime => "{value} 前",
        MessageKey::FormatElapsed => "已过 {value}%",
        MessageKey::InitInitializing => "[agy-hud] 正在初始化...",
        MessageKey::InitMacosNote => {
            "[agy-hud] 提示：若状态栏尚未显示，请在 agy 中执行 /statusline 或开启新会话。"
        }
    }
}

fn zh_hant_msg(key: MessageKey) -> &'static str {
    match key {
        MessageKey::LabelContext => "上下文",
        MessageKey::LabelUsage => "用量",
        MessageKey::LabelWeekly => "本週",
        MessageKey::LabelApproxRam => "記憶體",
        MessageKey::LabelPromptCache => "快取",
        MessageKey::LabelCacheHitRate => "快取命中",
        MessageKey::LabelRules => "規則",
        MessageKey::LabelHooks => "Hook",
        MessageKey::LabelCost => "費用",
        MessageKey::LabelToday => "今日",
        MessageKey::LabelWeek => "本週",
        MessageKey::LabelTokens => "Token",
        MessageKey::LabelLastTurn => "上一輪",
        MessageKey::LabelSessionStarted => "開始",
        MessageKey::LabelLastReply => "上次回覆",
        MessageKey::LabelAdvisor => "顧問",
        MessageKey::LabelCompactions => "壓縮次數",
        MessageKey::LabelAgents => "代理",
        MessageKey::LabelWorkflows => "工作流",
        MessageKey::StatusLimitReached => "已達上限",
        MessageKey::StatusAllTodosComplete => "全部完成",
        MessageKey::StatusExpired => "已過期",
        MessageKey::FormatResets => "重置於",
        MessageKey::FormatResetsIn => "重置剩餘",
        MessageKey::FormatAbsoluteTime => "{time}",
        MessageKey::FormatUntilTime => "至 {time}",
        MessageKey::FormatIn => "輸入",
        MessageKey::FormatCache => "快取",
        MessageKey::FormatOut => "輸出",
        MessageKey::FormatTok => "tok",
        MessageKey::FormatTokPerSec => "tok/s",
        MessageKey::FormatJustNow => "剛剛",
        MessageKey::FormatRelativeTime => "{value} 前",
        MessageKey::FormatElapsed => "已過 {value}%",
        MessageKey::InitInitializing => "[agy-hud] 正在初始化...",
        MessageKey::InitMacosNote => {
            "[agy-hud] 提示：若狀態列尚未顯示，請在 agy 中執行 /statusline 或開啟新工作階段。"
        }
    }
}

fn pt_br_msg(key: MessageKey) -> &'static str {
    match key {
        MessageKey::LabelContext => "Contexto",
        MessageKey::LabelUsage => "Uso",
        MessageKey::LabelWeekly => "Semanal",
        MessageKey::LabelApproxRam => "RAM aprox.",
        MessageKey::LabelPromptCache => "Cache",
        MessageKey::LabelCacheHitRate => "Acerto de cache",
        MessageKey::LabelRules => "regras",
        MessageKey::LabelHooks => "hooks",
        MessageKey::LabelCost => "Custo",
        MessageKey::LabelToday => "Hoje",
        MessageKey::LabelWeek => "Semana",
        MessageKey::LabelTokens => "Tokens",
        MessageKey::LabelLastTurn => "Último turno",
        MessageKey::LabelSessionStarted => "Início",
        MessageKey::LabelLastReply => "Última resposta",
        MessageKey::LabelAdvisor => "Consultor",
        MessageKey::LabelCompactions => "Compactações",
        MessageKey::LabelAgents => "Agentes",
        MessageKey::LabelWorkflows => "Fluxos",
        MessageKey::StatusLimitReached => "Limite atingido",
        MessageKey::StatusAllTodosComplete => "Todas as tarefas concluídas",
        MessageKey::StatusExpired => "expirado",
        MessageKey::FormatResets => "reinicia",
        MessageKey::FormatResetsIn => "reinicia em",
        MessageKey::FormatAbsoluteTime => "às {time}",
        MessageKey::FormatUntilTime => "até {time}",
        MessageKey::FormatIn => "entrada",
        MessageKey::FormatCache => "cache",
        MessageKey::FormatOut => "saída",
        MessageKey::FormatTok => "tok",
        MessageKey::FormatTokPerSec => "tok/s",
        MessageKey::FormatJustNow => "agora",
        MessageKey::FormatRelativeTime => "há {value}",
        MessageKey::FormatElapsed => "{value}% decorrido",
        MessageKey::InitInitializing => "[agy-hud] Inicializando...",
        MessageKey::InitMacosNote => {
            "[agy-hud] Observação: execute /statusline ou inicie uma nova sessão do agy para exibir o HUD."
        }
    }
}
