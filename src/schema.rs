use crate::config::{HudConfig, get_dotted_path};
use serde_json::Value;

#[derive(Debug, Clone, Copy)]
pub struct SchemaEntry {
    pub key: &'static str,
    pub value_type: &'static str,
    pub description: &'static str,
    pub free_text: bool,
}

pub const SCHEMA_ENTRIES: &[SchemaEntry] = &[
    SchemaEntry {
        key: "language",
        value_type: "\"en\" | \"zh\" | \"zh-Hans\" | \"zh-Hant\" | \"zh-TW\" | \"pt-BR\"",
        description: "HUD label language (default \"en\"). Use \"zh\" or \"zh-Hans\" for Simplified Chinese.",
        free_text: false,
    },
    SchemaEntry {
        key: "lineLayout",
        value_type: "\"compact\" | \"expanded\"",
        description: "Layout: \"expanded\" (multi-line) or \"compact\" (single header line + activity)",
        free_text: false,
    },
    SchemaEntry {
        key: "showSeparators",
        value_type: "true | false",
        description: "Draw a dim horizontal rule between the session header and activity lines",
        free_text: false,
    },
    SchemaEntry {
        key: "pathLevels",
        value_type: "1 | 2 | 3 | \"full\"",
        description: "Directory levels to show in project path, or \"full\" for full path",
        free_text: false,
    },
    SchemaEntry {
        key: "maxWidth",
        value_type: "positive integer | null",
        description: "Optional fallback terminal width when auto-detection is unavailable",
        free_text: false,
    },
    SchemaEntry {
        key: "forceMaxWidth",
        value_type: "true | false",
        description: "Always enforce maxWidth even when terminal width detection returns a smaller value",
        free_text: false,
    },
    SchemaEntry {
        key: "elementOrder",
        value_type: "HudElement[]",
        description: "Expanded-mode element order. Omit entries to hide them in expanded mode",
        free_text: false,
    },
    SchemaEntry {
        key: "projectLineOrder",
        value_type: "FirstLineSegment[]",
        description: "Optional leading order of segments within the first line in both layouts",
        free_text: false,
    },
    SchemaEntry {
        key: "gitStatus.enabled",
        value_type: "true | false",
        description: "Show git branch in HUD",
        free_text: false,
    },
    SchemaEntry {
        key: "gitStatus.showDirty",
        value_type: "true | false",
        description: "Show * for uncommitted changes",
        free_text: false,
    },
    SchemaEntry {
        key: "gitStatus.showAheadBehind",
        value_type: "true | false",
        description: "Show ↑N ↓N for ahead/behind remote",
        free_text: false,
    },
    SchemaEntry {
        key: "gitStatus.showFileStats",
        value_type: "true | false",
        description: "Show line diffs [+A -D] and changed files in expanded mode, or !M +A ✘D ?U in compact mode",
        free_text: false,
    },
    SchemaEntry {
        key: "gitStatus.showWorktree",
        value_type: "true | false",
        description: "Show linked git worktree name ⎇ name after branch",
        free_text: false,
    },
    SchemaEntry {
        key: "gitStatus.branchOverflow",
        value_type: "\"truncate\" | \"wrap\"",
        description: "Truncate git block inline or allow wrapping onto its own segment boundary",
        free_text: false,
    },
    SchemaEntry {
        key: "gitStatus.protectedBranches",
        value_type: "string[]",
        description: "Branch names to flag as 🚨branch🚨 in critical color",
        free_text: true,
    },
    SchemaEntry {
        key: "gitStatus.pushWarningThreshold",
        value_type: "integer >= 0",
        description: "Color ahead count in warning color at or above this unpushed count (0 disables)",
        free_text: false,
    },
    SchemaEntry {
        key: "gitStatus.pushCriticalThreshold",
        value_type: "integer >= 0",
        description: "Color ahead count in critical color at or above this unpushed count (0 disables)",
        free_text: false,
    },
    SchemaEntry {
        key: "jjStatus.enabled",
        value_type: "true | false",
        description: "Opt in to Jujutsu (jj) status when a .jj repo is detected",
        free_text: false,
    },
    SchemaEntry {
        key: "jjStatus.showDirty",
        value_type: "true | false",
        description: "Show * when jj working-copy commit has changes",
        free_text: false,
    },
    SchemaEntry {
        key: "jjStatus.showConflicts",
        value_type: "true | false",
        description: "Show !conflict when jj working-copy commit has unresolved conflicts",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showModel",
        value_type: "true | false",
        description: "Show model badge [Gemini 4 Carbon]",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showProject",
        value_type: "true | false",
        description: "Show the project path",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showLaunchDir",
        value_type: "true | false",
        description: "Prefix project path with launch directory when cwd moved deeper",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showAddedDirs",
        value_type: "true | false",
        description: "Show extra workspace directories (+dir)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.addedDirsLayout",
        value_type: "\"inline\" | \"line\"",
        description: "Render added dirs inline next to project or on their own Added dirs line",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showContextBar",
        value_type: "true | false",
        description: "Show visual context progress bar █████░░░░░",
        free_text: false,
    },
    SchemaEntry {
        key: "display.contextValue",
        value_type: "\"percent\" | \"tokens\" | \"remaining\" | \"both\"",
        description: "Context display value format",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showConfigCounts",
        value_type: "true | false",
        description: "Show AGENTS.md/GEMINI.md/CLAUDE.md, rules, MCPs, and hooks counts",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showCost",
        value_type: "true | false",
        description: "Show current session cost ($X.XX)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.estimateCost",
        value_type: "true | false",
        description: "Estimate missing costs from transcript tokens priced by display.costRates (~USD) and include them in enabled totals",
        free_text: false,
    },
    SchemaEntry {
        key: "display.costRates",
        value_type: "array of {model, input, cacheRead, output, cacheCreation}",
        description: "USD per million tokens for each model that estimateCost may price; a rate also covers the model's effort variants such as -high, and a model without a rate leaves the estimate unavailable",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showRoutedCost",
        value_type: "true | false",
        description: "Also show cost for Bedrock and Vertex cloud-routed sessions",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showDailyCost",
        value_type: "true | false",
        description: "Show today's cumulative spend across sessions (Today $X.XX)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showWeeklyCost",
        value_type: "true | false",
        description: "Show this week's cumulative spend across sessions (Week $X.XX)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.weeklyCostPeriod",
        value_type: "\"quota\" | \"monday\"..\"sunday\"",
        description: "Weekly cost reset boundary: quota window or calendar weekday",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showDuration",
        value_type: "true | false",
        description: "Show session elapsed duration ⏱ 5m",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showSpeed",
        value_type: "true | false",
        description: "Show latest response output generation speed (out: X.X tok/s)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showTokenBreakdown",
        value_type: "true | false",
        description: "Show (in: Xk, cache: Yk) once context reaches critical threshold",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showUsage",
        value_type: "true | false",
        description: "Show quota / rate-limit usage windows (5h, Weekly, 3p)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.usageValue",
        value_type: "\"percent\" | \"remaining\"",
        description: "Show quota percentage used or remaining",
        free_text: false,
    },
    SchemaEntry {
        key: "display.usageBarEnabled",
        value_type: "true | false",
        description: "Render quota windows with visual progress bars",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showResetLabel",
        value_type: "true | false",
        description: "Show 'resets in' / '重置剩余' prefix before countdowns",
        free_text: false,
    },
    SchemaEntry {
        key: "display.usageCompact",
        value_type: "true | false",
        description: "Short text quota form 5h: 25% (1h 30m)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showModelScopedUsage",
        value_type: "true | false",
        description: "Show additional model-scoped quota buckets (e.g. 3p-5h, 3p-weekly)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.usagePace",
        value_type: "true | false",
        description: "Grade quota consumption pace and mark ▲ when projected to exhaust before reset",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showTools",
        value_type: "true | false",
        description: "Show live running tools (◐) and completed tool counts (✓ ×N)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showSkills",
        value_type: "true | false",
        description: "Show active Skills invoked during the session",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showMcp",
        value_type: "true | false",
        description: "Show active MCP servers invoked during the session",
        free_text: false,
    },
    SchemaEntry {
        key: "display.toolNameMaxLength",
        value_type: "integer >= 0",
        description: "Maximum displayed tool-name length (0 keeps full names)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.toolsMaxVisible",
        value_type: "integer >= 0",
        description: "Maximum completed tools shown before +N more (0 unlimited)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.skillsMaxVisible",
        value_type: "integer >= 0",
        description: "Maximum skills shown before +N more (0 unlimited)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showAgents",
        value_type: "true | false",
        description: "Show running and recently completed subagents",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showTodos",
        value_type: "true | false",
        description: "Show update_steps / TodoWrite step progress",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showSessionName",
        value_type: "true | false",
        description: "Show conversation title or custom session name",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showAuth",
        value_type: "true | false",
        description: "Show plan tier / auth method (e.g. Google AI Pro)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showAuthUser",
        value_type: "true | false",
        description: "Show logged-in account identifier next to auth plan",
        free_text: false,
    },
    SchemaEntry {
        key: "display.authUserFullEmail",
        value_type: "true | false",
        description: "Show full email address instead of local part",
        free_text: false,
    },
    SchemaEntry {
        key: "display.authUserLength",
        value_type: "integer >= 0",
        description: "Max characters of account name before truncating with … (0 full)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showClaudeCodeVersion",
        value_type: "true | false",
        description: "Show running CLI version (AGY v1.6.0 / CC v...)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showEffortLevel",
        value_type: "true | false",
        description: "Show reasoning effort in model badge (○ low, ◔ medium, ◑ high, ◕ xhigh, ● max)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.effortFormat",
        value_type: "\"full\" | \"symbol\" | \"text\"",
        description: "Reasoning effort badge format",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showAgentEffort",
        value_type: "true | false",
        description: "Show subagent reasoning effort from subagent transcript",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showMemoryUsage",
        value_type: "true | false",
        description: "Show approximate system RAM usage bar in expanded layout",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showPromptCache",
        value_type: "true | false",
        description: "Show prompt cache expiry status",
        free_text: false,
    },
    SchemaEntry {
        key: "display.promptCacheFormat",
        value_type: "\"absolute\" | \"relative\"",
        description: "Prompt cache expiry time format",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showCacheHitRate",
        value_type: "true | false",
        description: "Show session prompt-cache hit rate (Cache hit X%)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showSessionTokens",
        value_type: "true | false",
        description: "Show cumulative session token totals (in, out, cache)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showLastTurnTokens",
        value_type: "true | false",
        description: "Show tokens consumed in the latest turn",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showOutputStyle",
        value_type: "true | false",
        description: "Show output style / cycle mode (e.g. mode: auto / style: Explanatory)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showSessionStartDate",
        value_type: "true | false",
        description: "Show session start timestamp",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showLastResponseAt",
        value_type: "true | false",
        description: "Show relative time since last assistant reply",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showCompactions",
        value_type: "true | false",
        description: "Show context compaction count when > 0",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showAgentCount",
        value_type: "true | false",
        description: "Show running subagents count segment (Agents: N)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showWorkflowCount",
        value_type: "true | false",
        description: "Show running workflows count segment (Workflows: N)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.mergeGroups",
        value_type: "HudElement[][]",
        description: "Expanded-mode groups that share a line when adjacent and fitting terminal width",
        free_text: false,
    },
    SchemaEntry {
        key: "display.rightAlign",
        value_type: "HudElement[]",
        description: "Right-align anchor elements within merged rows",
        free_text: false,
    },
    SchemaEntry {
        key: "display.contextWarningThreshold",
        value_type: "0..100",
        description: "Context percentage warning threshold (default 70)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.contextCriticalThreshold",
        value_type: "0..100",
        description: "Context percentage critical threshold (default 85)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.usageThreshold",
        value_type: "0..100",
        description: "Hide usage display until a window reaches this percentage (0 always shows)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.usageCautionThreshold",
        value_type: "0..100",
        description: "Usage percentage caution band threshold (0 disables)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.usageWarningThreshold",
        value_type: "0..100",
        description: "Usage percentage warning band threshold (default 75)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.usageCriticalThreshold",
        value_type: "0..100",
        description: "Usage percentage critical band threshold (default 90)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.sevenDayThreshold",
        value_type: "0..100",
        description: "Show 7-day weekly window once used percentage >= threshold (default 80, 0 always)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.environmentThreshold",
        value_type: "integer >= 0",
        description: "Hide config counts until total >= threshold",
        free_text: false,
    },
    SchemaEntry {
        key: "display.externalUsagePath",
        value_type: "path",
        description: "Optional absolute path to external usage snapshot JSON",
        free_text: true,
    },
    SchemaEntry {
        key: "display.externalUsageWritePath",
        value_type: "path",
        description: "Optional absolute .json path to export private usage snapshot",
        free_text: true,
    },
    SchemaEntry {
        key: "display.externalUsageFreshnessMs",
        value_type: "integer >= 0",
        description: "Maximum age in ms for external usage snapshot (default 300000)",
        free_text: false,
    },
    SchemaEntry {
        key: "display.modelFormat",
        value_type: "\"full\" | \"compact\" | \"short\"",
        description: "Model display name formatting mode",
        free_text: false,
    },
    SchemaEntry {
        key: "display.modelOverride",
        value_type: "string <= 80",
        description: "Manual model badge text override",
        free_text: true,
    },
    SchemaEntry {
        key: "display.modelSource",
        value_type: "\"auto\" | \"stdin\" | \"transcript\"",
        description: "Source for model name resolution",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showProvider",
        value_type: "true | false",
        description: "Show provider prefix inside model badge [Provider | Model]",
        free_text: false,
    },
    SchemaEntry {
        key: "display.providerName",
        value_type: "string <= 40",
        description: "Explicit provider name label",
        free_text: true,
    },
    SchemaEntry {
        key: "display.customLine",
        value_type: "string <= 80",
        description: "Custom text badge rendered on the first line",
        free_text: true,
    },
    SchemaEntry {
        key: "display.customLinePosition",
        value_type: "\"first\" | \"last\"",
        description: "Place customLine at the start or end of the first line",
        free_text: false,
    },
    SchemaEntry {
        key: "display.timeFormat",
        value_type: "\"relative\" | \"absolute\" | \"both\" | \"elapsed\" | \"elapsedAndAbsolute\"",
        description: "Quota reset window time display mode",
        free_text: false,
    },
    SchemaEntry {
        key: "display.hourCycle",
        value_type: "\"auto\" | \"h11\" | \"h12\" | \"h23\" | \"h24\"",
        description: "Wall-clock hour cycle for absolute reset times",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showClockSeconds",
        value_type: "true | false",
        description: "Include seconds in wall-clock reset times",
        free_text: false,
    },
    SchemaEntry {
        key: "display.showAdvisor",
        value_type: "true | false",
        description: "Show advisor / orchestrator model segment on project line",
        free_text: false,
    },
    SchemaEntry {
        key: "display.advisorOverride",
        value_type: "string <= 80",
        description: "Manual advisor model label override",
        free_text: true,
    },
    SchemaEntry {
        key: "display.autoCompactWindow",
        value_type: "positive integer | null",
        description: "Compute context percentage against custom auto-compact token window",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.context",
        value_type: "color",
        description: "Base color for context bar and percentage",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.usage",
        value_type: "color",
        description: "Base color for quota bars and percentages",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.warning",
        value_type: "color",
        description: "Warning color for context thresholds",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.usageWarning",
        value_type: "color",
        description: "Warning color for quota bars near threshold",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.usageCaution",
        value_type: "color",
        description: "Caution color for quota bars in caution band",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.critical",
        value_type: "color",
        description: "Critical color for limit-reached and critical thresholds",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.model",
        value_type: "color",
        description: "Color for model badge",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.project",
        value_type: "color",
        description: "Color for project path",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.git",
        value_type: "color",
        description: "Color for git:(...) wrapper and worktree",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.gitBranch",
        value_type: "color",
        description: "Color for git branch and status counts",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.label",
        value_type: "color",
        description: "Color for secondary labels and metadata",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.custom",
        value_type: "color",
        description: "Color for customLine text",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.barFilled",
        value_type: "1 char",
        description: "Character for filled portion of progress bars (default █)",
        free_text: false,
    },
    SchemaEntry {
        key: "colors.barEmpty",
        value_type: "1 char",
        description: "Character for empty portion of progress bars (default ░)",
        free_text: false,
    },
];

pub fn find_schema_entry(key: &str) -> Option<&'static SchemaEntry> {
    SCHEMA_ENTRIES.iter().find(|e| e.key == key)
}

/// Format matching schema entries for `agy-hud schema [words...]`.
pub fn schema_lines(words: &[String]) -> Vec<String> {
    let default_val = serde_json::to_value(HudConfig::default()).unwrap_or(Value::Null);
    let needles: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();

    SCHEMA_ENTRIES
        .iter()
        .filter(|entry| {
            if needles.is_empty() {
                return true;
            }
            let hay = format!(
                "{} {} {}",
                entry.key.to_lowercase(),
                entry.value_type.to_lowercase(),
                entry.description.to_lowercase()
            );
            needles.iter().all(|n| hay.contains(n))
        })
        .map(|entry| {
            let def_json = get_dotted_path(&default_val, entry.key)
                .and_then(|v| serde_json::to_string(v).ok())
                .unwrap_or_else(|| "null".to_owned());
            format!(
                "{} = {} ({}): {}",
                entry.key, def_json, entry.value_type, entry.description
            )
        })
        .collect()
}
