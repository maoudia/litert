//! LiteRT models published on Hugging Face (`litert-community`), narrowed to
//! files this computer can run. Parsing and filtering are pure.

use serde_json::Value;

use crate::engine::Backend;

pub const API: &str = "https://huggingface.co/api/models";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub id: String,
    pub downloads: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogFile {
    pub repo: String,
    pub file: String,
    pub size: u64,
    pub downloads: u64,
}

/// Vendor accelerator a build targets. NVIDIA is a GPU one (TensorRT RTX).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Npu {
    Nvidia,
    Apple,
    Intel,
    Qualcomm,
    MediaTek,
    Tensor,
}

impl Npu {
    pub const ALL: [Npu; 6] = [
        Npu::Nvidia,
        Npu::Apple,
        Npu::Intel,
        Npu::Qualcomm,
        Npu::MediaTek,
        Npu::Tensor,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Npu::Nvidia => "NVIDIA RTX",
            Npu::Apple => "Apple",
            Npu::Intel => "Intel",
            Npu::Qualcomm => "Qualcomm",
            Npu::MediaTek => "MediaTek",
            Npu::Tensor => "Google Tensor",
        }
    }
}

impl Npu {
    /// Name of the vendor's mark among the icons.
    pub fn icon(self) -> &'static str {
        match self {
            Npu::Nvidia => "nvidia",
            Npu::Apple => "apple",
            Npu::Intel => "intel",
            Npu::Qualcomm => "qualcomm",
            Npu::MediaTek => "mediatek",
            Npu::Tensor => "google",
        }
    }
}

/// How the catalog is ordered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Popular,
    Smallest,
    Largest,
    Name,
}

impl Sort {
    pub const ALL: [Sort; 4] = [Sort::Popular, Sort::Smallest, Sort::Largest, Sort::Name];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Popular => "Most downloaded",
            Sort::Smallest => "Smallest",
            Sort::Largest => "Largest",
            Sort::Name => "Name",
        }
    }

    /// Ties keep the order the files arrived in.
    pub fn apply(self, files: &mut [&CatalogFile]) {
        match self {
            Sort::Popular => files.sort_by_key(|f| std::cmp::Reverse(f.downloads)),
            Sort::Smallest => files.sort_by_key(|f| f.size),
            Sort::Largest => files.sort_by_key(|f| std::cmp::Reverse(f.size)),
            Sort::Name => files.sort_by_cached_key(|f| f.file.to_lowercase()),
        }
    }
}

/// The model's page on Hugging Face.
pub fn page_url(repo: &str) -> String {
    format!("https://huggingface.co/{repo}")
}

/// The model card, ready for the markdown renderer.
pub fn readme_from(api: &str, repo: &str) -> Result<String, String> {
    let site = api.trim_end_matches("/api/models");
    let text = ureq::get(format!("{site}/{repo}/raw/main/README.md"))
        .call()
        .and_then(|mut response| response.body_mut().read_to_string())
        .map_err(|e| format!("Hugging Face unreachable: {e}"))?;
    Ok(crate::markdown::card(&text))
}

/// `None` for the portable CPU/GPU builds.
pub fn npu(file: &str) -> Option<Npu> {
    let f = file.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| f.contains(k));
    if has(&["coreai"]) {
        Some(Npu::Apple)
    } else if has(&["intel"]) {
        Some(Npu::Intel)
    } else if has(&["qualcomm", ".sm8", "_sm8"]) {
        Some(Npu::Qualcomm)
    } else if has(&["mediatek", "_mt6"]) {
        Some(Npu::MediaTek)
    } else if has(&["tensor_g"]) {
        Some(Npu::Tensor)
    } else {
        None
    }
}

/// TensorRT RTX has no file names of its own: it accelerates the portable
/// build of the repo Google names for it.
fn for_vendor(f: &CatalogFile, vendor: Npu) -> bool {
    match vendor {
        Npu::Nvidia => f.repo.ends_with("/gemma-4-26B-A4B-it-litert-lm") && npu(&f.file).is_none(),
        _ => npu(&f.file) == Some(vendor),
    }
}

/// What a published build runs on: vendor builds are compiled for their NPU,
/// Google's `-it-gpu` files carry only the GPU decoder, and the portable ones
/// run on GPU and CPU.
pub fn runs(file: &str) -> &'static [Backend] {
    match npu(file) {
        Some(_) => &[Backend::Npu],
        None if file.to_lowercase().ends_with("-it-gpu.litertlm") => &[Backend::Gpu],
        None => &[Backend::Gpu, Backend::Cpu],
    }
}

/// The hardware a build that cannot load here was made for.
pub fn made_for(file: &str) -> Option<&'static str> {
    if runnable(file) {
        return None;
    }
    Some(match npu(file) {
        Some(Npu::Intel) => "For Intel PCs",
        Some(Npu::Qualcomm) => "For Qualcomm devices",
        Some(Npu::MediaTek) => "For MediaTek devices",
        Some(Npu::Tensor) => "For Pixel phones",
        Some(Npu::Apple | Npu::Nvidia) | None => "Not for this computer",
    })
}

/// What the file name says that the accelerator badges do not.
pub fn note(file: &str) -> Option<&'static str> {
    let f = file.to_lowercase();
    if f.contains("_4k_32k") {
        Some("Up to 32k context")
    } else if f.contains("_4k") {
        Some("4k context")
    } else if f.ends_with("-it-gpu.litertlm") {
        // Google's model card: built for the browser's memory limits.
        Some("Tuned for web")
    } else {
        None
    }
}

/// A model file for some computer: browser and uncompiled builds load nowhere.
pub fn listed(file: &str) -> bool {
    let f = file.to_lowercase();
    f.ends_with(".litertlm") && !f.contains("web") && !f.contains("uncompiled")
}

/// Android and other vendors' chip builds never load here.
pub fn runnable(file: &str) -> bool {
    listed(file)
        && match npu(file) {
            None => true,
            Some(Npu::Apple) => cfg!(target_os = "macos"),
            Some(_) => false,
        }
}

/// What a model is for when it is not for chat, told from its repo's name.
pub fn other_use(repo: &str) -> Option<&'static str> {
    let r = repo.to_lowercase();
    [
        ("embed", "Embeddings, not chat"),
        ("rerank", "Reranker, not chat"),
        ("asr", "Speech to text"),
        ("parakeet", "Speech to text"),
        ("whisper", "Speech to text"),
        ("tts", "Text to speech"),
        ("kokoro", "Text to speech"),
        ("ocr", "Text from images"),
    ]
    .into_iter()
    .find_map(|(key, label)| r.contains(key).then_some(label))
}

pub fn is_chat(repo: &str) -> bool {
    other_use(repo).is_none()
}

/// Registry id for an imported file: its name without extension, tidied.
pub fn registry_id(file: &str) -> String {
    file.trim_end_matches(".litertlm")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

/// Repos that hold at least one runnable file, in the API's order.
pub fn parse_repos(json: &Value) -> Vec<Repo> {
    json.as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            m["siblings"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|s| s["rfilename"].as_str().is_some_and(listed))
        })
        .filter_map(|m| {
            Some(Repo {
                id: m["id"].as_str()?.to_string(),
                downloads: m["downloads"].as_u64().unwrap_or(0),
            })
        })
        .collect()
}

pub fn parse_files(repo: &Repo, tree: &Value) -> Vec<CatalogFile> {
    tree.as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let file = f["path"].as_str().filter(|p| listed(p))?;
            Some(CatalogFile {
                repo: repo.id.clone(),
                file: file.to_string(),
                size: f["size"].as_u64()?,
                downloads: repo.downloads,
            })
        })
        .collect()
}

pub fn filter<'a>(
    files: &'a [CatalogFile],
    needle: &str,
    max_bytes: Option<u64>,
    chat_only: bool,
    vendor: Option<Npu>,
) -> Vec<&'a CatalogFile> {
    let needle = needle.to_lowercase();
    files
        .iter()
        .filter(|f| match vendor {
            None => runnable(&f.file),
            Some(v) => for_vendor(f, v),
        })
        .filter(|f| max_bytes.is_none_or(|max| f.size <= max))
        .filter(|f| !chat_only || is_chat(&f.repo))
        .filter(|f| {
            needle.is_empty()
                || f.repo.to_lowercase().contains(&needle)
                || f.file.to_lowercase().contains(&needle)
        })
        .collect()
}

fn get(url: &str) -> Result<Value, String> {
    ureq::get(url)
        .call()
        .map_err(|e| format!("Hugging Face unreachable: {e}"))?
        .body_mut()
        .read_json()
        .map_err(|e| format!("unreadable Hugging Face response: {e}"))
}

pub fn repos_from(api: &str) -> Result<Vec<Repo>, String> {
    let url =
        format!("{api}?author=litert-community&full=true&limit=1000&sort=downloads&direction=-1");
    Ok(parse_repos(&get(&url)?))
}

/// `owner/name` out of what was typed or pasted, when it can name a repo.
pub fn repo_id(typed: &str) -> Option<&str> {
    let id = typed
        .trim()
        .trim_start_matches("https://huggingface.co/")
        .trim_end_matches('/');
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with('.')
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let (owner, name) = id.split_once('/')?;
    (part(owner) && part(name)).then_some(id)
}

/// The files of one repo, whoever owns it.
pub fn repo_files(api: &str, id: &str) -> Result<Vec<CatalogFile>, String> {
    let info = get(&format!("{api}/{id}"))?;
    match parse_repos(&Value::Array(vec![info])).pop() {
        Some(repo) => files_from(api, &repo),
        None => Ok(Vec::new()),
    }
}

pub fn files_from(api: &str, repo: &Repo) -> Result<Vec<CatalogFile>, String> {
    let url = format!("{api}/{}/tree/main", repo.id);
    Ok(parse_files(repo, &get(&url)?))
}

/// Bytes `litert-lm` has on disk for `repo`: it streams into
/// `downloading/`, then moves the file into its Hugging Face cache.
pub fn fetched_bytes(cli_base: &std::path::Path, repo: &str) -> u64 {
    [
        cli_base.join("downloading"),
        cli_base.join("cache").join("huggingface").join(repo),
    ]
    .iter()
    .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten())
    .filter_map(|entry| entry.ok()?.metadata().ok())
    .filter(|meta| meta.is_file())
    .map(|meta| meta.len())
    .sum()
}

/// `$LITERT_LM_DIR`, else `~/.litert-lm`.
pub fn cli_base() -> Option<std::path::PathBuf> {
    base_from(|name| std::env::var_os(name))
}

fn base_from(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<std::path::PathBuf> {
    var("LITERT_LM_DIR").map(Into::into).or_else(|| {
        let home = var("HOME").or_else(|| var("USERPROFILE"))?;
        Some(std::path::PathBuf::from(home).join(".litert-lm"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_published_build_names_its_accelerators() {
        assert_eq!(runs("m_coreai_4k.litertlm"), [Backend::Npu]);
        assert_eq!(runs("m_intel_PTL.litertlm"), [Backend::Npu]);
        assert_eq!(runs("m.litertlm"), [Backend::Gpu, Backend::Cpu]);
        assert_eq!(runs("gemma-4-E2B-it-gpu.litertlm"), [Backend::Gpu]);
        assert!(listed("gemma-4-E2B-it-gpu.litertlm"));
    }

    #[test]
    fn files_sort_by_popularity_size_and_name() {
        let file = |file: &str, size, downloads| CatalogFile {
            repo: "o/r".into(),
            file: file.into(),
            size,
            downloads,
        };
        let all = [file("b", 2, 1), file("C", 1, 9), file("a", 3, 5)];
        let order = |sort: Sort| {
            let mut files: Vec<&CatalogFile> = all.iter().collect();
            sort.apply(&mut files);
            files.iter().map(|f| f.file.as_str()).collect::<String>()
        };
        assert_eq!(Sort::ALL.map(order), ["Cab", "Cba", "abC", "abC"]);
        assert_eq!(
            Sort::ALL.map(Sort::label),
            ["Most downloaded", "Smallest", "Largest", "Name"]
        );
        assert_eq!(page_url("o/r"), "https://huggingface.co/o/r");
    }

    #[test]
    fn every_vendor_has_its_mark() {
        assert_eq!(
            Npu::ALL.map(Npu::icon),
            ["nvidia", "apple", "intel", "qualcomm", "mediatek", "google"]
        );
    }

    #[test]
    fn filters_match_the_repo_or_the_file_and_nvidia_uses_the_named_repo() {
        let file = |repo: &str, file: &str| CatalogFile {
            repo: repo.into(),
            file: file.into(),
            size: 1,
            downloads: 0,
        };
        let rtx = file(
            "litert-community/gemma-4-26B-A4B-it-litert-lm",
            "gemma.litertlm",
        );
        let other = file("litert-community/Alpha", "beta.litertlm");
        assert!(for_vendor(&rtx, Npu::Nvidia));
        assert!(!for_vendor(&other, Npu::Nvidia));
        let files = [rtx, other];
        let found = |needle: &str| filter(&files, needle, None, false, None).len();
        assert_eq!((found("alpha"), found("beta"), found("nowhere")), (1, 1, 0));
        assert_eq!(cli_base(), base_from(|name| std::env::var_os(name)));
        assert!(cli_base().is_some_and(|dir| !dir.as_os_str().is_empty()));
    }

    #[test]
    fn chat_only_hides_other_models() {
        let file = |repo: &str| CatalogFile {
            repo: repo.into(),
            file: "m.litertlm".into(),
            size: 1,
            downloads: 0,
        };
        let files = [
            file("x/gemma-4-E2B-it-litert-lm"),
            file("x/embedding-model"),
        ];
        let kept = filter(&files, "", None, true, None);
        assert!(!kept.is_empty() && kept.iter().all(|f| is_chat(&f.repo)));
    }

    #[test]
    fn core_ai_builds_run_only_on_apple() {
        assert_eq!(runnable("m_coreai.litertlm"), cfg!(target_os = "macos"));
    }

    /// Answers one request with `body`.
    fn serve(status: &'static str, body: &'static str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        format!("http://{addr}")
    }

    #[test]
    fn only_owner_slash_name_is_a_repo() {
        assert_eq!(
            repo_id(" https://huggingface.co/a-b/c_d.e/ "),
            Some("a-b/c_d.e")
        );
        for typed in ["gemma", "a/", "/b", "a/b/c", "a/..", "a/b?x=1", "a b/c"] {
            assert_eq!(repo_id(typed), None, "{typed}");
        }
    }

    #[test]
    fn fetching_reads_the_api_and_names_its_failures() {
        let api = serve(
            "200 OK",
            r#"[{"id":"o/r","downloads":3,"siblings":[{"rfilename":"a.litertlm"}]}]"#,
        );
        let repos = repos_from(&api).unwrap();
        assert_eq!((repos[0].id.as_str(), repos[0].downloads), ("o/r", 3));
        let api = serve("200 OK", r#"[{"path":"a.litertlm","size":5}]"#);
        assert_eq!(files_from(&api, &repos[0]).unwrap()[0].size, 5);
        let down = repos_from(&serve("500 Oops", "")).unwrap_err();
        assert!(down.starts_with("Hugging Face unreachable"), "{down}");
        let bad = files_from(&serve("200 OK", "<html>"), &repos[0]).unwrap_err();
        assert!(bad.starts_with("unreadable Hugging Face response"), "{bad}");
    }

    #[test]
    fn the_cli_base_prefers_its_variable_then_a_home() {
        let base = |set: &'static [(&str, &str)]| {
            base_from(|name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into()))
        };
        let home = |h: &str| Some(std::path::Path::new(h).join(".litert-lm"));
        assert_eq!(
            base(&[("LITERT_LM_DIR", "/d"), ("HOME", "/h")]),
            Some("/d".into())
        );
        assert_eq!(base(&[("HOME", "/h"), ("USERPROFILE", "/u")]), home("/h"));
        assert_eq!(base(&[("USERPROFILE", "/u")]), home("/u"));
        assert_eq!(base(&[]), None);
    }

    #[test]
    fn each_vendor_is_read_from_the_file_name() {
        for (file, vendor) in [
            ("m_coreai.litertlm", Some(Npu::Apple)),
            ("m_intel.litertlm", Some(Npu::Intel)),
            ("m.qualcomm.litertlm", Some(Npu::Qualcomm)),
            ("m.sm8750.litertlm", Some(Npu::Qualcomm)),
            ("m_sm8750.litertlm", Some(Npu::Qualcomm)),
            ("m.mediatek.litertlm", Some(Npu::MediaTek)),
            ("m_mt6989.litertlm", Some(Npu::MediaTek)),
            ("m_tensor_g5.litertlm", Some(Npu::Tensor)),
            ("m.litertlm", None),
        ] {
            assert_eq!(npu(file), vendor, "{file}");
        }
        assert_eq!(
            Npu::ALL.map(Npu::label),
            [
                "NVIDIA RTX",
                "Apple",
                "Intel",
                "Qualcomm",
                "MediaTek",
                "Google Tensor"
            ]
        );
    }

    #[test]
    fn a_vendor_filter_shows_only_that_npu() {
        let file = |file: &str| CatalogFile {
            repo: "o/r".into(),
            file: file.into(),
            size: 1,
            downloads: 0,
        };
        let files = [
            file("m.litertlm"),
            file("m_intel_LNL.litertlm"),
            file("m_q4.sm8750.litertlm"),
            file("m_Google_Tensor_G5.litertlm"),
        ];
        let names = |v| {
            filter(&files, "", None, false, v)
                .iter()
                .map(|f| f.file.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(None), ["m.litertlm"]);
        assert_eq!(names(Some(Npu::Intel)), ["m_intel_LNL.litertlm"]);
        assert_eq!(names(Some(Npu::Qualcomm)), ["m_q4.sm8750.litertlm"]);
        assert_eq!(names(Some(Npu::Tensor)), ["m_Google_Tensor_G5.litertlm"]);
        assert!(names(Some(Npu::Nvidia)).is_empty());
    }

    #[test]
    fn progress_counts_the_repo_cache_files() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(fetched_bytes(base.path(), "o/r"), 0);
        let dir = base.path().join("cache/huggingface/o/r");
        std::fs::create_dir_all(&dir).unwrap();
        let partial = base.path().join("downloading");
        std::fs::create_dir_all(&partial).unwrap();
        std::fs::write(partial.join("tmpabc"), [0; 7]).unwrap();
        assert_eq!(fetched_bytes(base.path(), "o/r"), 7);
        std::fs::rename(partial.join("tmpabc"), dir.join("model")).unwrap();
        assert_eq!(fetched_bytes(base.path(), "o/r"), 7);
    }
    use serde_json::json;

    #[test]
    fn keeps_only_files_this_machine_can_run() {
        assert!(runnable("gemma.litertlm"));
        for f in [
            "g_Google_Tensor_G5.litertlm",
            "g_Qualcomm_SM8550.litertlm",
            "g-web.litertlm",
            "g_intel_PTL.litertlm",
            "readme.md",
        ] {
            assert!(!runnable(f), "{f}");
        }
    }

    #[test]
    fn parses_and_filters_the_catalog() {
        let repos = parse_repos(&json!([
            {"id": "c/Small", "downloads": 9, "siblings": [{"rfilename": "a.litertlm"}]},
            {"id": "c/Android", "siblings": [{"rfilename": "a_Qualcomm_X.litertlm"}]},
        ]));
        // Vendor builds stay listed for the NPU filter.
        assert_eq!(repos.len(), 2);
        let files = parse_files(
            &repos[0],
            &json!([{"path": "a.litertlm", "size": 500}, {"path": "b.litertlm", "size": 5000}]),
        );
        assert_eq!(filter(&files, "", Some(1000), true, None).len(), 1);
        assert_eq!(filter(&files, "B.LITERT", None, true, None).len(), 1);
        assert!(!is_chat("c/embeddinggemma"));
        assert_eq!(registry_id("Qwen3_0.6B.litertlm"), "qwen3-0.6b");
    }

    #[test]
    fn a_build_says_what_it_is_for() {
        assert_eq!(made_for("m.litertlm"), None);
        for (file, device) in [
            ("m_intel_LNL.litertlm", "For Intel PCs"),
            ("m_qualcomm_qcs8275.litertlm", "For Qualcomm devices"),
            ("m_mediatek_mt6993.litertlm", "For MediaTek devices"),
            ("m_Google_Tensor_G5.litertlm", "For Pixel phones"),
            ("m_web.litertlm", "Not for this computer"),
        ] {
            assert_eq!(made_for(file), Some(device), "{file}");
        }
        let apple = made_for("m_coreai_4k.litertlm");
        assert_eq!(
            apple,
            (!cfg!(target_os = "macos")).then_some("Not for this computer")
        );
        assert_eq!(note("m_coreai_4k_32k.litertlm"), Some("Up to 32k context"));
        assert_eq!(note("m_coreai_4k.litertlm"), Some("4k context"));
        assert_eq!(note("m-it-gpu.litertlm"), Some("Tuned for web"));
        assert_eq!(note("m.litertlm"), None);
    }

    #[test]
    fn a_model_that_cannot_chat_says_what_it_does() {
        assert_eq!(
            other_use("o/embeddinggemma-300m"),
            Some("Embeddings, not chat")
        );
        assert_eq!(other_use("o/whisper-tiny"), Some("Speech to text"));
        assert_eq!(other_use("o/gemma-4"), None);
    }
}
