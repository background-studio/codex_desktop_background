use std::sync::Arc;

#[cfg(test)]
use std::{fs, path::Path};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::models::{DisplaySettings, MediaKind};

mod generated {
    include!(concat!(env!("OUT_DIR"), "/payload_assets.rs"));
}

const REVIEW_SHADOW_STYLE_ID: &str = "codex-background-review-shadow-style";
const MAX_INLINE_MEDIA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EARLY_INLINE_MEDIA_BYTES: usize = 192 * 1024;
const MAX_EARLY_SCRIPT_BYTES: usize = 400 * 1024;
const MEDIA_URL_SENTINEL: &str = "background-studio-media://pending";
pub const PENDING_MEDIA_URL_KEY: &str = "__BACKGROUND_STUDIO_PENDING_MEDIA_URL__";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevisionInput<'a> {
    sha256: &'a str,
    display: &'a DisplaySettings,
    kind: &'a MediaKind,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PayloadConfig<'a> {
    media_url: &'a str,
    media_kind: &'a MediaKind,
    display: &'a DisplaySettings,
    revision: &'a str,
}

#[derive(Clone)]
pub struct ActivePayload {
    pub script: String,
    pub revision: String,
    pub media_bytes: Arc<[u8]>,
    pub media_mime_type: String,
    pub early_script: Option<String>,
}

fn digest(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    format!("{:x}", hasher.finalize())
}

fn render_script(
    media_url: &str,
    media_kind: &MediaKind,
    display: &DisplaySettings,
    payload_revision: &str,
) -> Result<String, String> {
    let serialized = serde_json::to_string(&PayloadConfig {
        media_url,
        media_kind,
        display,
        revision: payload_revision,
    })
    .map_err(|error| error.to_string())?
    .replace('<', "\\u003c");
    let css =
        serde_json::to_string(generated::BACKGROUND_CSS).map_err(|error| error.to_string())?;
    let review_css =
        serde_json::to_string(generated::REVIEW_SHADOW_CSS).map_err(|error| error.to_string())?;
    let review_style_id =
        serde_json::to_string(REVIEW_SHADOW_STYLE_ID).map_err(|error| error.to_string())?;
    Ok(generated::PAYLOAD_TEMPLATE
        .replace("${serialized}", &serialized)
        .replace("${css}", &css)
        .replace("${reviewShadowCss}", &review_css)
        .replace("${reviewShadowStyleId}", &review_style_id))
}

pub fn build_active_payload_from_bytes(
    bytes: &[u8],
    mime_type: &str,
    kind: &MediaKind,
    display: &DisplaySettings,
) -> Result<ActivePayload, String> {
    if bytes.len() as u64 > MAX_INLINE_MEDIA_BYTES {
        return Err("背景媒体超过 64 MB 内嵌上限，请选择更小的文件。".to_string());
    }
    let file_digest = {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        format!("{:x}", hasher.finalize())
    };
    let revision_input = serde_json::to_vec(&RevisionInput {
        sha256: &file_digest,
        display,
        kind,
    })
    .map_err(|error| error.to_string())?;
    let revision = digest(&[&revision_input]);
    let payload_revision = digest(&[
        revision.as_bytes(),
        generated::BACKGROUND_CSS.as_bytes(),
        generated::REVIEW_SHADOW_CSS.as_bytes(),
    ]);
    let sentinel_literal =
        serde_json::to_string(MEDIA_URL_SENTINEL).map_err(|error| error.to_string())?;
    let pending_expression = format!(
        "window[{}]",
        serde_json::to_string(PENDING_MEDIA_URL_KEY).map_err(|error| error.to_string())?
    );
    let inline_script = render_script(MEDIA_URL_SENTINEL, kind, display, &payload_revision)?;
    if !inline_script.contains(&sentinel_literal) {
        return Err("背景媒体占位符生成失败。".to_string());
    }
    let script = inline_script.replacen(&sentinel_literal, &pending_expression, 1);
    let early_script = if bytes.len() <= MAX_EARLY_INLINE_MEDIA_BYTES {
        let media_url = format!("data:{mime_type};base64,{}", STANDARD.encode(bytes));
        let candidate = render_script(&media_url, kind, display, &payload_revision)?;
        (candidate.len() <= MAX_EARLY_SCRIPT_BYTES).then_some(candidate)
    } else {
        None
    };
    Ok(ActivePayload {
        script,
        revision: payload_revision,
        media_bytes: Arc::from(bytes.to_vec()),
        media_mime_type: mime_type.to_string(),
        early_script,
    })
}

#[cfg(test)]
pub fn build_active_payload(
    mime_type: &str,
    kind: &MediaKind,
    media_path: &Path,
    display: &DisplaySettings,
) -> Result<ActivePayload, String> {
    let bytes = fs::read(media_path).map_err(|error| error.to_string())?;
    build_active_payload_from_bytes(&bytes, mime_type, kind, display)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MediaKind;
    use uuid::Uuid;

    #[test]
    fn builds_payload_from_canonical_typescript_resource() {
        let payload = build_active_payload_from_bytes(
            b"payload bytes",
            "image/png",
            &MediaKind::Image,
            &DisplaySettings::default(),
        )
        .unwrap();
        assert!(payload.script.contains("codex-background-layer"));
        assert!(payload.script.contains("diffs-container"));
        assert!(payload.script.contains(
            r#"#root div.fixed.inset-0 > div[class~="flex"][class~="h-full"][class~="w-full"][class~="items-center"][class~="justify-center"][class~="bg-token-main-surface-primary"]"#,
        ));
        assert!(payload.script.contains("electron:bg-surface"));
        assert!(payload.script.contains("border-default"));
        assert!(payload.script.contains("from-surface"));
        assert!(payload.script.contains("bg-surface-elevated-secondary"));
        assert!(payload.script.contains("bg-surface-elevated-secondary/50"));
        assert!(payload.script.contains("bg-surface-elevated-secondary/90"));
        assert!(payload.script.contains("bg-surface/70"));
        assert!(payload
            .script
            .contains("bg-[var(--app-shell-panel-background"));
        assert!(payload.script.contains("StickyActionBar"));
        assert!(payload.script.contains("bg-surface-secondary/92"));
        assert!(payload.script.contains("plugins-store-page-search"));
        assert!(payload.script.contains("_PageSurface_"));
        assert!(payload.script.contains(".sidebar-navigation"));
        assert!(payload.script.contains("_shell_"));
        assert!(payload.script.contains("shadow-card"));
        assert!(payload.script.contains("_capsule_"));
        assert!(payload.script.contains("_controlSurface_"));
        assert!(payload.script.contains("data-app-shell-frame"));
        assert!(payload.script.contains("data-app-shell-surface-backing"));
        assert!(payload.script.contains("data-app-shell-main-surface"));
        assert!(payload.script.contains("#app-shell-sidebar"));
        assert!(payload.script.contains("data-app-shell-fade"));
        assert!(payload.script.contains("data-app-shell-tabs"));
        assert!(payload.script.contains("data-composer-utility-rail"));
        assert!(payload.script.contains("ComposerSurface-"));
        assert!(payload.script.contains("data-app-shell-main-pane"));
        assert!(payload.script.contains("messaging-root"));
        assert!(payload.script.contains("composer-disclaimer"));
        assert!(payload.script.contains("reply-chain-backdrop"));
        assert!(payload.script.contains("data-dot-sidebar"));
        assert!(payload.script.contains("videoSurface-"));
        assert!(payload.script.contains("data-app-shell-page-surface"));
        assert!(generated::BACKGROUND_CSS.contains(r#"[class~="icon-xs"][class~="rounded-2xs"]"#));
        assert!(generated::BACKGROUND_CSS
            .contains(r#"[class*="activity-header"] :is(span, div, svg, img)"#));
        assert!(generated::BACKGROUND_CSS.contains(r#"[data-code-block="true"]"#));
        assert!(generated::BACKGROUND_CSS.contains(r#"[class*="CodeSurface-"]"#));
        assert!(generated::BACKGROUND_CSS.contains(r#"[data-visualization-thread-frame] webview"#));
        assert!(payload.script.contains("data-space-preview-stage"));
        assert!(payload.script.contains("shiftWithTranscript-"));
        assert!(payload.script.contains("data-app-shell-active-page"));
        assert!(payload.script.contains("data-radix-popper-content-wrapper"));
        assert!(payload.script.contains("file-tree-container"));
        assert!(payload.script.contains("--trees-bg-override"));
        assert!(payload.script.contains("--diffs-bg-buffer"));
        assert!(payload.script.contains("@layer unsafe"));
        assert!(payload.script.contains("rounded-2xl"));
        assert!(payload.script.contains("candidate.decode()"));
        assert!(payload
            .script
            .contains("previousMedia.replaceWith(activeMedia)"));
        assert!(payload.script.contains("__CODEX_BACKGROUND_RUN_SEQ__"));
        assert!(payload.script.contains("previous?.suspend"));
        assert!(payload.script.contains(PENDING_MEDIA_URL_KEY));
        assert!(!payload.script.contains("data:image/png;base64,"));
        assert!(payload
            .early_script
            .as_deref()
            .is_some_and(|script| script.contains("data:image/png;base64,")));
        assert_eq!(payload.media_bytes.as_ref(), b"payload bytes");
        assert_eq!(payload.revision.len(), 64);
    }

    #[test]
    fn keeps_large_media_out_of_cdp_script() {
        let root = std::env::temp_dir().join(format!("codex-large-payload-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("large.png");
        let bytes = vec![0x5a; 1024 * 1024];
        fs::write(&path, &bytes).unwrap();
        let payload = build_active_payload(
            "image/png",
            &MediaKind::Image,
            &path,
            &DisplaySettings::default(),
        )
        .unwrap();
        assert_eq!(payload.media_bytes.len(), bytes.len());
        assert!(payload.early_script.is_none());
        assert!(payload.script.len() < MAX_EARLY_SCRIPT_BYTES);
        assert!(!payload.script.contains("data:image/png;base64,"));
        let _ = fs::remove_dir_all(root);
    }
}
