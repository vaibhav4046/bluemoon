//! Pinned local ONNX speech model catalog + SHA-256 verified downloader.
//!
//! Entries are Whisper models, the Parakeet transducer and the Silero voice
//! detector in sherpa-onnx format, pinned to an exact Hugging Face revision with file sizes and
//! SHA-256 digests, stored under `%LOCALAPPDATA%\bluemoon\models`. The built-in
//! engine in `local_onnx` loads them; `whisper-local` remains a separate
//! provider for whatever models a local server supports.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};

fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, Copy)]
pub struct ModelFileSpec {
    pub local_name: &'static str,
    pub remote_path: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct LocalSpeechModel {
    pub spec: &'static str,
    pub folder: &'static str,
    pub repo: &'static str,
    pub revision: &'static str,
    pub kind: &'static str,
    pub files: &'static [ModelFileSpec],
}

pub const DEFAULT_MODEL: &str = "sherpa:whisper-base.en";

pub const CATALOG: &[LocalSpeechModel] = &[
    LocalSpeechModel {
        spec: "sherpa:parakeet-v3",
        folder: "sherpa-parakeet-tdt-0.6b-v3",
        repo: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
        revision: "47ae16ffe8296c615b38407145d645adf5f9e8c0",
        kind: "sherpa-transducer",
        files: &[
            ModelFileSpec {
                local_name: "encoder.int8.onnx",
                remote_path: "encoder.int8.onnx",
                bytes: 653312901,
                sha256: "269c3819b33395c9a85b68afa6378d76cb52ccb2f38cb9e657285c23e0a1ebe8",
            },
            ModelFileSpec {
                local_name: "decoder.int8.onnx",
                remote_path: "decoder.int8.onnx",
                bytes: 11845274,
                sha256: "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
            },
            ModelFileSpec {
                local_name: "joiner.int8.onnx",
                remote_path: "joiner.int8.onnx",
                bytes: 6355277,
                sha256: "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
            },
            ModelFileSpec {
                local_name: "tokens.txt",
                remote_path: "tokens.txt",
                bytes: 93939,
                sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
            },
        ],
    },
    LocalSpeechModel {
        spec: "sherpa:silero-vad",
        folder: "silero-vad",
        repo: "csukuangfj/vad",
        revision: "fba88cd2e921609e7675c3aaf51e0b9b295da4bc",
        kind: "sherpa-vad",
        files: &[ModelFileSpec {
            local_name: "silero_vad.onnx",
            remote_path: "silero_vad.onnx",
            bytes: 1807522,
            sha256: "a35ebf52fd3ce5f1469b2a36158dba761bc47b973ea3382b3186ca15b1f5af28",
        }],
    },
    LocalSpeechModel {
        spec: "sherpa:whisper-tiny.en",
        folder: "sherpa-whisper-tiny.en",
        repo: "csukuangfj/sherpa-onnx-whisper-tiny.en",
        revision: "d026532c022fa99fd789d6b32446a1df7b6bfc43",
        kind: "sherpa-whisper",
        files: &[
            ModelFileSpec {
                local_name: "tiny.en-encoder.int8.onnx",
                remote_path: "tiny.en-encoder.int8.onnx",
                bytes: 12_937_772,
                sha256: "0ce578b827c94a961aacb8fa14b02f096504b337e5c94be37c36238cbe3e8bc6",
            },
            ModelFileSpec {
                local_name: "tiny.en-decoder.int8.onnx",
                remote_path: "tiny.en-decoder.int8.onnx",
                bytes: 89_853_865,
                sha256: "06c0e6ff6348d427e51839219d1c886c18cfdf411e629e33f5e1679bff9c1527",
            },
            ModelFileSpec {
                local_name: "tiny.en-tokens.txt",
                remote_path: "tiny.en-tokens.txt",
                bytes: 835_554,
                sha256: "306cd27f03c1a714eca7108e03d66b7dc042abe8c258b44c199a7ed9838dd930",
            },
        ],
    },
    LocalSpeechModel {
        spec: "sherpa:whisper-base.en",
        folder: "sherpa-whisper-base.en",
        repo: "csukuangfj/sherpa-onnx-whisper-base.en",
        revision: "59eea950fc76df2453efb57e6c0fd334548e8ffe",
        kind: "sherpa-whisper",
        files: &[
            ModelFileSpec {
                local_name: "base.en-encoder.int8.onnx",
                remote_path: "base.en-encoder.int8.onnx",
                bytes: 29_120_534,
                sha256: "ef6b936f4c9b1d90a3b68634b60c4ed8576b26172b33c2535ec0e933c9edb823",
            },
            ModelFileSpec {
                local_name: "base.en-decoder.int8.onnx",
                remote_path: "base.en-decoder.int8.onnx",
                bytes: 130_669_978,
                sha256: "f7162ad6db2dbef16cfaeaa7f945b9d7dd9c1b8d472f6aca82f2273d185e4d41",
            },
            ModelFileSpec {
                local_name: "base.en-tokens.txt",
                remote_path: "base.en-tokens.txt",
                bytes: 835_554,
                sha256: "306cd27f03c1a714eca7108e03d66b7dc042abe8c258b44c199a7ed9838dd930",
            },
        ],
    },
    LocalSpeechModel {
        spec: "sherpa:whisper-tiny",
        folder: "sherpa-whisper-tiny",
        repo: "csukuangfj/sherpa-onnx-whisper-tiny",
        revision: "65176e2deb88badc814a94058666cadccc29b61c",
        kind: "sherpa-whisper",
        files: &[
            ModelFileSpec {
                local_name: "tiny-encoder.int8.onnx",
                remote_path: "tiny-encoder.int8.onnx",
                bytes: 12_937_772,
                sha256: "d24fb083ae3b1041fc24e97971d60e280c9342201fbb67b0ab428a8b4a51a434",
            },
            ModelFileSpec {
                local_name: "tiny-decoder.int8.onnx",
                remote_path: "tiny-decoder.int8.onnx",
                bytes: 89_855_401,
                sha256: "d2fece8dd42771f1df975c6c0445770d0c292bf7547c2cae04a6c0cc57540925",
            },
            ModelFileSpec {
                local_name: "tiny-tokens.txt",
                remote_path: "tiny-tokens.txt",
                bytes: 816_730,
                sha256: "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126",
            },
        ],
    },
    LocalSpeechModel {
        spec: "sherpa:whisper-base",
        folder: "sherpa-whisper-base",
        repo: "csukuangfj/sherpa-onnx-whisper-base",
        revision: "bb53ee204431c90d314c1cc08d28d23e5b7927cc",
        kind: "sherpa-whisper",
        files: &[
            ModelFileSpec {
                local_name: "base-encoder.int8.onnx",
                remote_path: "base-encoder.int8.onnx",
                bytes: 29_120_534,
                sha256: "0b8fb1304b6109976038efff5ace81720e00386f3ff6b54ee8c75291ca0a1e11",
            },
            ModelFileSpec {
                local_name: "base-decoder.int8.onnx",
                remote_path: "base-decoder.int8.onnx",
                bytes: 130_672_026,
                sha256: "9759d217388a01b3a4c7c15533201067b48ae819c4daafc8624e64b9409dc02d",
            },
            ModelFileSpec {
                local_name: "base-tokens.txt",
                remote_path: "base-tokens.txt",
                bytes: 816_730,
                sha256: "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126",
            },
        ],
    },
    LocalSpeechModel {
        spec: "sherpa:whisper-small",
        folder: "sherpa-whisper-small",
        repo: "csukuangfj/sherpa-onnx-whisper-small",
        revision: "8f3c18b358db4d1f2fc1eae49d75cd20989e4309",
        kind: "sherpa-whisper",
        files: &[
            ModelFileSpec {
                local_name: "small-encoder.int8.onnx",
                remote_path: "small-encoder.int8.onnx",
                bytes: 112_442_483,
                sha256: "4cbe7b22fa9026b843b60a68640c747de05bafb1a11b57edc0e66c232d9f33a9",
            },
            ModelFileSpec {
                local_name: "small-decoder.int8.onnx",
                remote_path: "small-decoder.int8.onnx",
                bytes: 262_226_114,
                sha256: "acad50b5c782696e91b55914cc5ab4f756f1532f76e22aa6fc615f39fb69a8ee",
            },
            ModelFileSpec {
                local_name: "small-tokens.txt",
                remote_path: "small-tokens.txt",
                bytes: 816_730,
                sha256: "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126",
            },
        ],
    },
];

pub fn is_local_spec(spec: &str) -> bool {
    CATALOG.iter().any(|m| m.spec == spec)
}

pub fn find_model(spec: &str) -> Option<&'static LocalSpeechModel> {
    CATALOG.iter().find(|m| m.spec == spec)
}

pub fn models_root() -> PathBuf {
    if let Ok(override_dir) =
        std::env::var("BLUEMOON_MODELS_DIR").or_else(|_| std::env::var("FREEFALL_MODELS_DIR"))
    {
        if !override_dir.trim().is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    let base = dirs::data_local_dir()
        .or_else(dirs::data_dir)
        .unwrap_or_else(std::env::temp_dir);
    base.join("bluemoon").join("models")
}

pub fn model_dir(spec: &str) -> Option<PathBuf> {
    find_model(spec).map(|m| models_root().join(m.folder))
}

pub fn installed(spec: &str) -> bool {
    let Some(m) = find_model(spec) else {
        return false;
    };
    let dir = models_root().join(m.folder);
    m.files.iter().all(|f| {
        std::fs::metadata(dir.join(f.local_name))
            .map(|md| md.is_file() && md.len() == f.bytes)
            .unwrap_or(false)
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeechModelStatus {
    pub spec: String,
    pub kind: String,
    /// What runs this model: `in-process` for the built-in ONNX engine, or
    /// `whisper-local` for an external loopback server.
    pub engine: String,
    pub total_mb: f64,
    pub installed: bool,
    pub path: String,
}

pub fn list_models() -> Vec<SpeechModelStatus> {
    let root = models_root();
    CATALOG
        .iter()
        .map(|m| {
            let total_bytes: u64 = m.files.iter().map(|f| f.bytes).sum();
            let engine = if m.kind == "sherpa-vad" || crate::local_onnx::LOADABLE.contains(&m.spec)
            {
                "in-process"
            } else {
                "whisper-local"
            };
            SpeechModelStatus {
                spec: m.spec.into(),
                kind: m.kind.into(),
                engine: engine.into(),
                total_mb: (total_bytes as f64) / (1024.0 * 1024.0),
                installed: installed(m.spec),
                path: root.join(m.folder).to_string_lossy().into_owned(),
            }
        })
        .collect()
}

pub fn remove(spec: &str) -> Result<(), String> {
    let Some(dir) = model_dir(spec) else {
        return Err(format!("unknown speech model {spec:?}"));
    };
    if !dir.exists() {
        return Ok(());
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("cannot remove model: {e}"))
}

/// Download all pinned files for `spec` and verify exact byte lengths & SHA-256.
pub async fn install<F>(spec: &str, mut on_progress: F) -> Result<PathBuf, String>
where
    F: FnMut(f64),
{
    let m = find_model(spec).ok_or_else(|| format!("unknown speech model {spec:?}"))?;
    let dir = models_root().join(m.folder);
    install_to_base(m, &dir, "https://huggingface.co", &mut on_progress).await?;
    Ok(dir)
}

pub async fn install_to_base<F>(
    model: &LocalSpeechModel,
    dir: &Path,
    hf_base: &str,
    on_progress: &mut F,
) -> Result<(), String>
where
    F: FnMut(f64),
{
    use futures_util::StreamExt;

    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create model dir: {e}"))?;
    let total: u64 = model.files.iter().map(|f| f.bytes).sum::<u64>().max(1);
    let mut done_before = 0u64;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| e.to_string())?;

    for f in model.files {
        let target = dir.join(f.local_name);
        if target
            .metadata()
            .is_ok_and(|md| md.is_file() && md.len() == f.bytes)
        {
            done_before += f.bytes;
            on_progress((done_before as f64 / total as f64).clamp(0.0, 1.0));
            continue;
        }
        let part = dir.join(format!("{}.part", f.local_name));
        let url = format!(
            "{}/{}/resolve/{}/{}",
            hf_base.trim_end_matches('/'),
            model.repo,
            model.revision,
            f.remote_path
        );
        let resp = client
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("download failed for {}: {e}", f.local_name))?;
        if !resp.status().is_success() {
            return Err(format!(
                "download failed for {}: HTTP {}",
                f.local_name,
                resp.status().as_u16()
            ));
        }

        let mut file =
            std::fs::File::create(&part).map_err(|e| format!("cannot write .part file: {e}"))?;
        let mut hasher = Sha256::new();
        let mut got = 0u64;
        let mut stream = resp.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            let chunk = match chunk_res {
                Ok(c) => c,
                Err(e) => {
                    drop(file);
                    let _ = std::fs::remove_file(&part);
                    return Err(format!("stream failed for {}: {e}", f.local_name));
                }
            };
            got += chunk.len() as u64;
            if got > f.bytes {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err(format!(
                    "downloaded file {} exceeded expected {} bytes",
                    f.local_name, f.bytes
                ));
            }
            if let Err(e) = file.write_all(&chunk) {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err(format!("write failed: {e}"));
            }
            hasher.update(&chunk);
            on_progress(((done_before + got) as f64 / total as f64).clamp(0.0, 1.0));
        }
        drop(file);
        let hex = hex_digest(&hasher.finalize());
        if got != f.bytes || hex != f.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(format!(
                "checksum/size mismatch for {}: got {} bytes ({}), expected {} bytes ({})",
                f.local_name, got, hex, f.bytes, f.sha256
            ));
        }
        std::fs::rename(&part, &target).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("cannot finalize {}: {e}", f.local_name)
        })?;
        done_before += f.bytes;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn catalog_has_the_pinned_models() {
        assert_eq!(CATALOG.len(), 7);
        assert!(is_local_spec("sherpa:whisper-tiny.en"));
        assert!(is_local_spec("sherpa:whisper-base.en"));
        assert!(is_local_spec("sherpa:whisper-tiny"));
        assert!(is_local_spec("sherpa:whisper-base"));
        assert!(is_local_spec("sherpa:whisper-small"));
        assert!(
            !is_local_spec("parakeet:v3"),
            "HF-format entries were retired"
        );
        for m in CATALOG {
            for f in m.files {
                assert_eq!(f.sha256.len(), 64, "bad sha256 len for {}", f.local_name);
                assert!(f.bytes > 0);
            }
        }
    }

    #[test]
    fn every_loadable_spec_is_in_the_catalog() {
        for spec in crate::local_onnx::LOADABLE {
            assert!(is_local_spec(spec), "{spec} is not in the catalog");
        }
    }

    #[test]
    fn engine_column_says_what_runs_each_model() {
        let models = list_models();
        assert_eq!(models.len(), CATALOG.len());
        for m in &models {
            assert_eq!(m.engine, "in-process", "{} should load in-process", m.spec);
        }
    }

    #[tokio::test]
    async fn download_verifies_sha256_and_rejects_corruption() {
        let payload = b"hello-bluemoon-speech";
        let good_sha = hex_digest(&Sha256::digest(payload));
        let static_payload: &'static [u8] = payload;
        let static_sha: &'static str = Box::leak(good_sha.into_boxed_str());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    static_payload.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.write_all(static_payload).await;
            }
        });

        let dir = std::env::temp_dir().join(format!("wf-speech-test-{}", uuid::Uuid::new_v4()));
        let good_files = Box::leak(Box::new([ModelFileSpec {
            local_name: "model.bin",
            remote_path: "model.bin",
            bytes: static_payload.len() as u64,
            sha256: static_sha,
        }]));
        let good_model = LocalSpeechModel {
            spec: "test:good",
            folder: "good",
            repo: "r/m",
            revision: "rev1",
            kind: "whisper",
            files: good_files,
        };
        let mut last_p = 0.0;
        install_to_base(&good_model, &dir, &format!("http://{addr}"), &mut |p| {
            last_p = p;
        })
        .await
        .unwrap();
        assert!((last_p - 1.0).abs() < 1e-6);
        assert!(dir.join("model.bin").is_file());

        let dir_bad = std::env::temp_dir().join(format!("wf-speech-bad-{}", uuid::Uuid::new_v4()));
        let bad_files = Box::leak(Box::new([ModelFileSpec {
            local_name: "model.bin",
            remote_path: "model.bin",
            bytes: static_payload.len() as u64,
            sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        }]));
        let bad_model = LocalSpeechModel {
            files: bad_files,
            ..good_model
        };
        assert!(
            install_to_base(&bad_model, &dir_bad, &format!("http://{addr}"), &mut |_| {})
                .await
                .is_err()
        );
        assert!(!dir_bad.join("model.bin").exists());
        assert!(!dir_bad.join("model.bin.part").exists());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir_bad);
    }
}
