use crate::config::{HudConfig, LineLayout};
use crate::sanitize::sanitize_display_text;
use crate::types::{
    FileChangeType, FileStats, GitRepoIdentity, GitStatus, LineDiff, StdinData, TrackedFile,
    VcsKind,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Collect VCS status (`jj` when opted in and `.jj` exists, otherwise `git`).
pub fn collect_vcs_status(config: &HudConfig, stdin: &StdinData) -> Option<GitStatus> {
    let cwd_str = stdin.cwd.as_deref().or_else(|| {
        stdin
            .workspace
            .as_ref()
            .and_then(|w| w.current_dir.as_deref())
    })?;
    let cwd = Path::new(cwd_str);
    if !cwd.is_dir() {
        return fallback_stdin_branch(config, stdin);
    }

    let vcs_hint = stdin
        .vcs
        .as_ref()
        .and_then(|v| v.vcs_type.as_deref())
        .map(str::trim);

    if config.jj_status.enabled && (vcs_hint == Some("jj") || has_ancestor_dir(cwd, ".jj")) {
        return collect_jj_status(cwd);
    }

    if let Some(hint) = vcs_hint
        && !hint.is_empty()
        && !hint.eq_ignore_ascii_case("git")
        && !hint.eq_ignore_ascii_case("jj")
        && find_dot_git_entry(cwd).is_none()
    {
        return None;
    }

    if !config.git_status.enabled {
        return None;
    }

    let repo_identity = stdin
        .workspace
        .as_ref()
        .and_then(|w| w.repo.clone())
        .or_else(|| detect_github_repo_from_git(cwd));

    let worktree_name = stdin
        .workspace
        .as_ref()
        .and_then(|w| w.git_worktree.clone())
        .or_else(|| stdin.worktree.as_ref().and_then(|wt| wt.name.clone()))
        .or_else(|| detect_linked_worktree_name(cwd));

    let status_out = run_git(
        cwd,
        &[
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v2",
            "--branch",
            "-uall",
        ],
    );

    let Some(porcelain) = status_out else {
        return fallback_head_or_stdin(cwd, stdin, repo_identity.as_ref(), worktree_name);
    };

    let want_line_diffs =
        config.git_status.show_file_stats && config.line_layout == LineLayout::Expanded;
    let numstat = if want_line_diffs {
        run_git(cwd, &["--no-optional-locks", "diff", "HEAD", "--numstat"])
    } else {
        None
    };

    if let Some(mut parsed) = parse_git_porcelain_v2(
        &porcelain,
        numstat.as_deref(),
        repo_identity.as_ref(),
        worktree_name.clone(),
    ) {
        if parsed.branch == "(detached)"
            && let Some(desc) = run_git(
                cwd,
                &["--no-optional-locks", "describe", "--tags", "--exact-match"],
            )
        {
            let tag = desc.trim();
            if !tag.is_empty() {
                parsed.branch = tag.to_owned();
                parsed.branch_url = github_ref_url(repo_identity.as_ref(), &parsed.branch);
            }
        }
        return Some(parsed);
    }

    fallback_head_or_stdin(cwd, stdin, repo_identity.as_ref(), worktree_name)
}

fn fallback_stdin_branch(config: &HudConfig, stdin: &StdinData) -> Option<GitStatus> {
    if !config.git_status.enabled {
        return None;
    }
    let branch = stdin
        .workspace
        .as_ref()
        .and_then(|w| w.branch.as_deref())
        .map(str::trim)
        .filter(|b| !b.is_empty())?;
    let repo = stdin.workspace.as_ref().and_then(|w| w.repo.as_ref());
    Some(GitStatus {
        branch: branch.to_owned(),
        branch_url: github_ref_url(repo, branch),
        worktree_name: stdin
            .workspace
            .as_ref()
            .and_then(|w| w.git_worktree.clone()),
        ..GitStatus::default()
    })
}

fn fallback_head_or_stdin(
    cwd: &Path,
    stdin: &StdinData,
    repo: Option<&GitRepoIdentity>,
    worktree_name: Option<String>,
) -> Option<GitStatus> {
    let branch = read_dot_git_head_branch(cwd).or_else(|| {
        stdin
            .workspace
            .as_ref()
            .and_then(|w| w.branch.as_deref())
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(ToOwned::to_owned)
    })?;
    Some(GitStatus {
        branch_url: github_ref_url(repo, &branch),
        branch,
        worktree_name,
        ..GitStatus::default()
    })
}

/// Pure parser for `git status --porcelain=v2 --branch` and optional `git diff --numstat`.
pub fn parse_git_porcelain_v2(
    porcelain: &str,
    numstat: Option<&str>,
    repo: Option<&GitRepoIdentity>,
    worktree_name: Option<String>,
) -> Option<GitStatus> {
    let mut oid: Option<String> = None;
    let mut head: Option<String> = None;
    let mut ahead = 0usize;
    let mut behind = 0usize;
    let mut stats = FileStats::default();
    let mut dirty = false;

    for line in porcelain.lines() {
        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            let val = rest.trim();
            if val != "(initial)" && !val.is_empty() {
                oid = Some(val.to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.head ") {
            let val = rest.trim();
            if !val.is_empty() {
                head = Some(val.to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for tok in rest.split_whitespace() {
                if let Some(a) = tok.strip_prefix('+') {
                    ahead = a.parse::<usize>().unwrap_or(0);
                } else if let Some(b) = tok.strip_prefix('-') {
                    behind = b.parse::<usize>().unwrap_or(0);
                }
            }
        } else if let Some(rest) = line.strip_prefix("? ") {
            dirty = true;
            if !rest.trim().is_empty() {
                stats.untracked = stats.untracked.saturating_add(1);
            }
        } else if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("u ") {
            dirty = true;
            parse_tracked_entry(line, &mut stats);
        }
    }

    let branch = match head.as_deref() {
        Some("(detached)") => {
            if let Some(sha) = &oid
                && sha.len() >= 7
                && sha.bytes().all(|b| b.is_ascii_hexdigit())
            {
                format!("detached:{}", &sha[..7])
            } else {
                return None;
            }
        }
        Some(name) => name.to_owned(),
        None => return None,
    };

    let branch_url = github_ref_url(repo, &branch);
    let mut status = GitStatus {
        branch,
        is_dirty: dirty,
        ahead,
        behind,
        file_stats: None,
        line_diff: None,
        branch_url,
        vcs: VcsKind::Git,
        conflict: false,
        worktree_name,
    };

    if !dirty {
        return Some(status);
    }

    if let Some(ns) = numstat {
        let diffs = parse_numstat(ns);
        let mut total = LineDiff::default();
        for d in diffs.values() {
            total.added = total.added.saturating_add(d.added);
            total.deleted = total.deleted.saturating_add(d.deleted);
        }
        for file in &mut stats.tracked_files {
            if let Some(d) = diffs.get(&file.full_path).copied() {
                file.line_diff = Some(d);
            }
        }
        status.line_diff = Some(total);
    }

    status.file_stats = Some(stats);
    Some(status)
}

fn parse_tracked_entry(line: &str, stats: &mut FileStats) {
    // Format for `1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>`
    // Format for `2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\t<origPath>`
    // Format for `u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>`
    let kind_prefix = line.as_bytes().first().copied().unwrap_or(b'1');
    let field_count = match kind_prefix {
        b'1' => 8,
        b'2' => 9,
        b'u' => 10,
        _ => return,
    };

    let mut iter = line.splitn(field_count + 1, ' ');
    let _rec_type = iter.next();
    let xy = iter.next().unwrap_or("..");
    for _ in 2..field_count {
        let _ = iter.next();
    }
    let raw_tail = iter.next().unwrap_or("").trim();
    let full_path = if kind_prefix == b'2' {
        raw_tail.split('\t').next().unwrap_or(raw_tail)
    } else {
        raw_tail
    };
    if full_path.is_empty() {
        return;
    }

    let change_type = classify_xy(xy);
    match change_type {
        FileChangeType::Added => stats.added = stats.added.saturating_add(1),
        FileChangeType::Deleted => stats.deleted = stats.deleted.saturating_add(1),
        FileChangeType::Modified => stats.modified = stats.modified.saturating_add(1),
    }

    let basename = full_path.rsplit('/').next().unwrap_or(full_path).to_owned();
    stats.tracked_files.push(TrackedFile {
        basename,
        full_path: full_path.to_owned(),
        change_type,
        line_diff: None,
    });
}

fn classify_xy(xy: &str) -> FileChangeType {
    let bytes = xy.as_bytes();
    let x = bytes.first().copied().unwrap_or(b'.');
    let y = bytes.get(1).copied().unwrap_or(b'.');
    if x == b'A' || y == b'A' {
        FileChangeType::Added
    } else if x == b'D' || y == b'D' {
        FileChangeType::Deleted
    } else {
        FileChangeType::Modified
    }
}

pub fn parse_numstat(output: &str) -> HashMap<String, LineDiff> {
    let mut map = HashMap::new();
    for line in output.lines() {
        let mut parts = line.splitn(3, '\t');
        let Some(add_s) = parts.next() else { continue };
        let Some(del_s) = parts.next() else { continue };
        let Some(path_s) = parts.next() else { continue };
        let added = add_s.parse::<u64>().unwrap_or(0);
        let deleted = del_s.parse::<u64>().unwrap_or(0);
        let clean_path = resolve_rename_path(path_s.trim());
        let entry = map.entry(clean_path).or_insert_with(LineDiff::default);
        entry.added = entry.added.saturating_add(added);
        entry.deleted = entry.deleted.saturating_add(deleted);
    }
    map
}

fn resolve_rename_path(raw: &str) -> String {
    // Handle `dir/{old => new}/file.rs` or `old => new`
    if let (Some(open), Some(close)) = (raw.find('{'), raw.find('}'))
        && open < close
        && let Some((_, new_part)) = raw[open + 1..close].split_once(" => ")
    {
        return format!("{}{new_part}{}", &raw[..open], &raw[close + 1..]);
    }
    if let Some((_, new_part)) = raw.split_once(" => ") {
        return new_part.to_owned();
    }
    raw.to_owned()
}

pub fn github_ref_url(repo: Option<&GitRepoIdentity>, git_ref: &str) -> Option<String> {
    let r = repo?;
    if r.host.as_deref() != Some("github.com") {
        return None;
    }
    let owner = r.owner.as_deref()?;
    let name = r.name.as_deref()?;
    if !is_safe_github_slug(owner) || !is_safe_github_slug(name) {
        return None;
    }
    let base = format!("https://github.com/{owner}/{name}");
    if let Some(sha) = git_ref.strip_prefix("detached:")
        && !sha.is_empty()
        && sha.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Some(format!("{base}/commit/{sha}"));
    }
    let encoded_ref = git_ref
        .split('/')
        .map(percent_encode_segment)
        .collect::<Vec<_>>()
        .join("/");
    Some(format!("{base}/tree/{encoded_ref}"))
}

fn is_safe_github_slug(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn percent_encode_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for b in seg.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            let hi = char::from_digit(u32::from(b >> 4), 16)
                .unwrap_or('0')
                .to_ascii_uppercase();
            let lo = char::from_digit(u32::from(b & 0x0f), 16)
                .unwrap_or('0')
                .to_ascii_uppercase();
            out.push('%');
            out.push(hi);
            out.push(lo);
        }
    }
    out
}

fn collect_jj_status(cwd: &Path) -> Option<GitStatus> {
    let mut cmd = Command::new("jj");
    cmd.current_dir(cwd).args([
        "log",
        "--no-graph",
        "--ignore-working-copy",
        "-r",
        "@",
        "-T",
        "bookmarks ++ \"\\t\" ++ change_id.shortest(8) ++ \"\\t\" ++ empty ++ \"\\t\" ++ conflict",
    ]);
    let output =
        crate::probes::run_command_with_timeout(&mut cmd, std::time::Duration::from_millis(800))?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    parse_jj_status(&text)
}

/// Pure parser for Jujutsu (`jj`) status template output.
pub fn parse_jj_status(output: &str) -> Option<GitStatus> {
    let line = output.lines().next()?.trim_matches('\r');
    let parts: Vec<&str> = line.split('\t').collect();
    if parts.len() < 4 {
        return None;
    }
    let bookmarks = sanitize_display_text(parts[0]).trim().to_owned();
    let change_id = sanitize_display_text(parts[1]).trim().to_owned();
    let is_empty = parts[2].trim() == "true";
    let conflict = parts[3].trim() == "true";

    let branch = if !bookmarks.is_empty() {
        bookmarks
    } else if !change_id.is_empty() {
        change_id
    } else {
        return None;
    };

    Some(GitStatus {
        branch,
        is_dirty: !is_empty,
        ahead: 0,
        behind: 0,
        file_stats: None,
        line_diff: None,
        branch_url: None,
        vcs: VcsKind::Jj,
        conflict,
        worktree_name: None,
    })
}

fn run_git(cwd: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(args);
    let out =
        crate::probes::run_command_with_timeout(&mut cmd, std::time::Duration::from_millis(800))?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn has_ancestor_dir(start: &Path, marker: &str) -> bool {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if dir.join(marker).is_dir() {
            return true;
        }
        cur = dir.parent();
    }
    false
}

fn find_dot_git_entry(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        let candidate = dir.join(".git");
        if candidate.exists() {
            return Some(candidate);
        }
        cur = dir.parent();
    }
    None
}

fn detect_linked_worktree_name(cwd: &Path) -> Option<String> {
    let dot_git = find_dot_git_entry(cwd)?;
    if !dot_git.is_file() {
        return None;
    }
    let text = fs::read_to_string(dot_git).ok()?;
    let gitdir = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    let norm = gitdir.replace('\\', "/");
    let (_, wt_name) = norm.rsplit_once("/worktrees/")?;
    let clean = wt_name.trim_matches('/');
    (!clean.is_empty()).then(|| clean.to_owned())
}

fn read_dot_git_head_branch(cwd: &Path) -> Option<String> {
    let dot_git = find_dot_git_entry(cwd)?;
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let text = fs::read_to_string(&dot_git).ok()?;
        let rel = text.lines().next()?.strip_prefix("gitdir:")?.trim();
        dot_git.parent()?.join(rel)
    };
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let trimmed = head.trim();
    if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
        return (!branch.is_empty()).then(|| branch.to_owned());
    }
    if trimmed.len() >= 7 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(format!("detached:{}", &trimmed[..7]));
    }
    None
}

fn detect_github_repo_from_git(cwd: &Path) -> Option<GitRepoIdentity> {
    let url = run_git(
        cwd,
        &[
            "--no-optional-locks",
            "config",
            "--get",
            "remote.origin.url",
        ],
    )?;
    parse_github_remote_url(url.trim())
}

pub fn parse_github_remote_url(remote: &str) -> Option<GitRepoIdentity> {
    let tail = remote
        .strip_prefix("https://github.com/")
        .or_else(|| remote.strip_prefix("ssh://git@github.com/"))
        .or_else(|| remote.strip_prefix("git@github.com:"))?;
    let cleaned = tail
        .trim_end_matches('/')
        .strip_suffix(".git")
        .unwrap_or(tail.trim_end_matches('/'));
    let (owner, name) = cleaned.split_once('/')?;
    if !is_safe_github_slug(owner) || !is_safe_github_slug(name) {
        return None;
    }
    Some(GitRepoIdentity {
        host: Some("github.com".to_owned()),
        owner: Some(owner.to_owned()),
        name: Some(name.to_owned()),
    })
}
