#!/usr/bin/env python3
"""離線驗證魔搭 (ModelScope) 備援網址與本地模型清單及中繼資料的一致性。"""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any
from urllib.parse import unquote, urlsplit

ALLOWED_SCHEME = "https"
ALLOWED_HOST = "www.modelscope.cn"

SHA256_RE = re.compile(r"^[0-9a-fA-F]{64}$")
REVISION_RE = re.compile(r"^[0-9a-f]{40}$")
REPO_SEGMENT_RE = re.compile(r"^[A-Za-z0-9._-]+$")
# RFC 3986 pchar（不含 %，% 另行檢查是否為合法 %XX 編碼）
ENCODED_SEGMENT_RE = re.compile(
    r"^(?:[A-Za-z0-9\-._~!$&'()*+,;=:@]|%[0-9a-fA-F]{2})+$"
)


@dataclass(frozen=True)
class ModelEntry:
    url: str
    path: str
    size: int
    sha256: str


@dataclass(frozen=True)
class MetadataEntry:
    path: str
    size: int
    sha256: str
    revision: str


@dataclass(frozen=True)
class ParsedMirrorUrl:
    owner: str
    repo: str
    revision: str
    decoded_path: str


def is_non_negative_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool) and value >= 0


def has_control_chars(text: str) -> bool:
    return any(ord(ch) < 32 or ord(ch) == 127 for ch in text)


def validate_relative_posix_path(path_value: str, label: str) -> str | None:
    """驗證相對 POSIX 路徑，拒絕空路徑、絕對路徑、反斜線、控制字元與路徑穿越。"""
    if not isinstance(path_value, str) or not path_value:
        return f"{label} 必須為非空字串"
    if has_control_chars(path_value):
        return f"{label} 包含非法控制字元：{path_value!r}"
    if "\\" in path_value:
        return f"{label} 不可包含反斜線（疑似路徑穿越）：{path_value!r}"
    if path_value.startswith("/") or path_value.endswith("/"):
        return f"{label} 不可為絕對路徑或以斜線結尾：{path_value!r}"
    segments = path_value.split("/")
    for seg in segments:
        if seg in ("", ".", ".."):
            return f"{label} 包含非法路徑片段或路徑穿越：{path_value!r}"
    return None


def validate_model_path(path_value: str) -> str | None:
    """驗證 models_full.json 的 path 欄位，拒絕控制字元與路徑穿越。"""
    if not isinstance(path_value, str) or not path_value:
        return "path 必須為非空字串"
    if has_control_chars(path_value):
        return f"path 包含非法控制字元：{path_value!r}"
    if path_value.startswith(("/", "\\")):
        return f"path 不可為絕對路徑：{path_value!r}"
    segments = re.split(r"[/\\]", path_value)
    if any(seg in ("", ".", "..") for seg in segments):
        return f"path 包含非法路徑片段或路徑穿越：{path_value!r}"
    return None


def parse_mirror_url(mirror_url: Any) -> tuple[ParsedMirrorUrl | None, str | None]:
    """解析並嚴格驗證魔搭備援網址。"""
    if not isinstance(mirror_url, str) or not mirror_url:
        return None, "備援網址必須為非空字串"
    if mirror_url != mirror_url.strip() or has_control_chars(mirror_url):
        return None, f"備援網址包含前後空白或控制字元：{mirror_url!r}"
    if "?" in mirror_url or "#" in mirror_url:
        return None, f"備援網址不可包含查詢參數或片段：{mirror_url}"

    parsed = urlsplit(mirror_url)
    if parsed.scheme != ALLOWED_SCHEME:
        return None, f"非允許的通訊協定（僅允許 {ALLOWED_SCHEME}）：{mirror_url}"
    if parsed.username is not None or parsed.password is not None:
        return None, f"備援網址不可包含使用者驗證資訊：{mirror_url}"
    if parsed.netloc != ALLOWED_HOST:
        return None, f"非允許網域（僅允許 {ALLOWED_HOST}）：{mirror_url}"

    raw_path = parsed.path
    if not raw_path.startswith("/"):
        return None, f"備援網址路徑格式錯誤：{mirror_url}"

    parts = raw_path.split("/")
    # 預期格式：['', 'models', owner, repo, 'resolve', revision, seg1, ...]
    if len(parts) < 7 or parts[1] != "models" or parts[4] != "resolve":
        return (
            None,
            "備援網址不符合格式 "
            "https://www.modelscope.cn/models/owner/repo/resolve/<40位小寫hex版本>/<URL編碼檔案路徑>："
            f"{mirror_url}",
        )

    owner = parts[2]
    repo = parts[3]
    revision = parts[5]
    raw_file_segments = parts[6:]

    for field_name, value in (("owner", owner), ("repo", repo)):
        if (
            not value
            or value in (".", "..")
            or ".." in value
            or not REPO_SEGMENT_RE.fullmatch(value)
        ):
            return None, f"備援網址 {field_name} 不合法或疑似路徑穿越：{value!r}（{mirror_url}）"

    if not REVISION_RE.fullmatch(revision):
        return None, f"備援網址版本必須為 40 位小寫十六進位字串：{revision!r}（{mirror_url}）"

    decoded_segments: list[str] = []
    for raw_seg in raw_file_segments:
        if not raw_seg:
            return None, f"備援網址檔案路徑包含空片段或結尾斜線：{mirror_url}"
        if not ENCODED_SEGMENT_RE.fullmatch(raw_seg):
            return None, f"備援網址檔案路徑未正確 URL 編碼或包含非法字元：{raw_seg!r}（{mirror_url}）"
        decoded_seg = unquote(raw_seg)
        if not decoded_seg or decoded_seg in (".", ".."):
            return None, f"備援網址檔案路徑包含路徑穿越片段：{raw_seg!r}（{mirror_url}）"
        if "/" in decoded_seg or "\\" in decoded_seg or has_control_chars(decoded_seg):
            return None, f"備援網址檔案路徑解碼後包含非法路徑分隔字元或控制字元：{raw_seg!r}（{mirror_url}）"
        decoded_segments.append(decoded_seg)

    decoded_path = "/".join(decoded_segments)
    path_err = validate_relative_posix_path(decoded_path, "備援網址解碼路徑")
    if path_err is not None:
        return None, f"{path_err}（{mirror_url}）"

    return (
        ParsedMirrorUrl(
            owner=owner,
            repo=repo,
            revision=revision,
            decoded_path=decoded_path,
        ),
        None,
    )


def load_json_file(file_path: Path, label: str, reject_duplicate_keys: bool = False) -> Any:
    if not file_path.is_file():
        raise ValueError(f"找不到 {label} 檔案：{file_path}")

    def _no_dup_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        result: dict[str, Any] = {}
        for key, val in pairs:
            if key in result:
                raise ValueError(f"{label} 包含重複鍵值：{key!r}")
            result[key] = val
        return result

    try:
        with file_path.open("r", encoding="utf-8") as fh:
            if reject_duplicate_keys:
                return json.load(fh, object_pairs_hook=_no_dup_pairs)
            return json.load(fh)
    except json.JSONDecodeError as exc:
        raise ValueError(f"{label} JSON 解析失敗（{file_path}）：{exc}") from exc
    except OSError as exc:
        raise ValueError(f"讀取 {label} 失敗（{file_path}）：{exc}") from exc


def load_models_full(path: Path, mirrors: dict[str, str]) -> tuple[dict[str, ModelEntry], list[str]]:
    raw = load_json_file(path, "models_full.json")
    if not isinstance(raw, list):
        raise ValueError("models_full.json 根節點必須為 JSON 陣列")

    models_by_url: dict[str, ModelEntry] = {}
    errors: list[str] = []

    for idx, item in enumerate(raw):
        prefix = f"models_full.json 第 {idx + 1} 筆"
        if not isinstance(item, dict):
            errors.append(f"{prefix} 必須為 JSON 物件")
            continue

        url = item.get("url")
        if isinstance(url, str) and url not in mirrors:
            continue  # 獨立下載的檔案不一定有 SHA-256
        model_path = item.get("path")
        size = item.get("size")
        sha256 = item.get("sha256")

        item_ok = True
        if not isinstance(url, str) or not url.strip():
            errors.append(f"{prefix} 的 url 必須為非空字串")
            item_ok = False
        path_err = validate_model_path(model_path)
        if path_err is not None:
            errors.append(f"{prefix} 的 {path_err}")
            item_ok = False
        if not is_non_negative_int(size):
            errors.append(f"{prefix} 的 size 必須為非負整數：{size!r}")
            item_ok = False
        if not isinstance(sha256, str) or not SHA256_RE.fullmatch(sha256):
            errors.append(f"{prefix} 的 sha256 必須為 64 位十六進位字串：{sha256!r}")
            item_ok = False

        if not item_ok:
            continue

        assert isinstance(url, str)
        assert isinstance(model_path, str)
        assert isinstance(size, int)
        assert isinstance(sha256, str)

        if url in models_by_url:
            errors.append(f"{prefix} 出現重複的來源網址：{url}")
            continue

        models_by_url[url] = ModelEntry(
            url=url,
            path=model_path,
            size=size,
            sha256=sha256.lower(),
        )

    return models_by_url, errors


def load_mirrors(path: Path) -> dict[str, Any]:
    raw = load_json_file(path, "mirrors.json", reject_duplicate_keys=True)
    if not isinstance(raw, dict):
        raise ValueError("mirrors.json 根節點必須為 JSON 物件（{原始網址: 魔搭備援網址}）")
    return raw


def load_repo_metadata(
    metadata_dir: Path,
    metadata_dir_resolved: Path,
    owner: str,
    repo: str,
) -> tuple[dict[str, MetadataEntry] | None, list[str]]:
    filename = f"{owner}__{repo}.json"
    candidate = metadata_dir / filename
    errors: list[str] = []

    try:
        resolved = candidate.resolve()
    except OSError as exc:
        return None, [f"無法解析中繼資料路徑 {candidate}：{exc}"]

    if not resolved.is_relative_to(metadata_dir_resolved) or resolved.parent != metadata_dir_resolved:
        return None, [f"中繼資料檔案路徑超出允許目錄（疑似路徑穿越）：{candidate}"]

    if not candidate.is_file():
        return None, [f"找不到對應的中繼資料檔案：{filename}"]

    try:
        raw = load_json_file(candidate, filename)
    except ValueError as exc:
        return None, [str(exc)]

    if not isinstance(raw, list):
        return None, [f"{filename} 根節點必須為 JSON 陣列"]

    entries: dict[str, MetadataEntry] = {}
    for idx, item in enumerate(raw):
        prefix = f"{filename} 第 {idx + 1} 筆"
        if not isinstance(item, dict):
            errors.append(f"{prefix} 必須為 JSON 物件")
            continue

        if item.get("Type") == "tree":
            continue  # 魔搭的資料夾只有路徑，沒有檔案雜湊
        m_path = item.get("Path")
        m_size = item.get("Size")
        m_sha256 = item.get("Sha256")
        m_revision = item.get("Revision")

        item_ok = True
        path_err = validate_relative_posix_path(m_path, "Path")
        if path_err is not None:
            errors.append(f"{prefix} 的 {path_err}")
            item_ok = False
        if not is_non_negative_int(m_size):
            errors.append(f"{prefix} 的 Size 必須為非負整數：{m_size!r}")
            item_ok = False
        if not isinstance(m_sha256, str) or not SHA256_RE.fullmatch(m_sha256):
            errors.append(f"{prefix} 的 Sha256 必須為 64 位十六進位字串：{m_sha256!r}")
            item_ok = False
        if not isinstance(m_revision, str) or not REVISION_RE.fullmatch(m_revision):
            errors.append(f"{prefix} 的 Revision 必須為 40 位小寫十六進位字串：{m_revision!r}")
            item_ok = False

        if not item_ok:
            continue

        assert isinstance(m_path, str)
        assert isinstance(m_size, int)
        assert isinstance(m_sha256, str)
        assert isinstance(m_revision, str)

        if m_path in entries:
            errors.append(f"{prefix} 出現重複的 Path：{m_path}")
            continue

        entries[m_path] = MetadataEntry(
            path=m_path,
            size=m_size,
            sha256=m_sha256.lower(),
            revision=m_revision,
        )

    return entries, errors


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="離線比對 models_full.json、mirrors.json 與魔搭中繼資料目錄。"
    )
    parser.add_argument("models_full", type=Path, help="models_full.json 檔案路徑")
    parser.add_argument("mirrors", type=Path, help="mirrors.json 檔案路徑")
    parser.add_argument("metadata_dir", type=Path, help="存放 owner__repo.json 的資料夾路徑")
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    models_path: Path = args.models_full
    mirrors_path: Path = args.mirrors
    metadata_dir: Path = args.metadata_dir

    if not metadata_dir.is_dir():
        print(f"錯誤：metadata_dir 不存在或不是資料夾：{metadata_dir}", file=sys.stderr)
        return 1

    try:
        metadata_dir_resolved = metadata_dir.resolve()
        mirrors = load_mirrors(mirrors_path)
        if not mirrors:
            raise ValueError("備援清單為空")
        models_by_url, errors = load_models_full(models_path, mirrors)
    except ValueError as exc:
        print(f"錯誤：{exc}", file=sys.stderr)
        return 1

    repo_cache: dict[tuple[str, str], dict[str, MetadataEntry] | None] = {}
    verified_count = 0
    verified_bytes = 0
    total_mirrors = len(mirrors)

    for orig_url, mirror_url in mirrors.items():
        entry_errors: list[str] = []

        model = models_by_url.get(orig_url)
        if model is None:
            entry_errors.append(f"來源網址不存在於 models_full.json：{orig_url}")

        parsed_mirror, url_err = parse_mirror_url(mirror_url)
        if url_err is not None:
            entry_errors.append(f"[{orig_url}] {url_err}")

        if parsed_mirror is not None:
            repo_key = (parsed_mirror.owner, parsed_mirror.repo)
            if repo_key not in repo_cache:
                repo_entries, repo_errors = load_repo_metadata(
                    metadata_dir,
                    metadata_dir_resolved,
                    parsed_mirror.owner,
                    parsed_mirror.repo,
                )
                repo_cache[repo_key] = repo_entries
                errors.extend(repo_errors)

            repo_entries = repo_cache[repo_key]
            if repo_entries is None:
                entry_errors.append(
                    f"[{orig_url}] 無法載入對應倉庫中繼資料：{parsed_mirror.owner}__{parsed_mirror.repo}.json"
                )
            else:
                meta = repo_entries.get(parsed_mirror.decoded_path)
                if meta is None:
                    entry_errors.append(
                        f"[{orig_url}] 中繼資料 {parsed_mirror.owner}__{parsed_mirror.repo}.json "
                        f"找不到對應路徑：{parsed_mirror.decoded_path}"
                    )
                else:
                    if meta.path != parsed_mirror.decoded_path:
                        entry_errors.append(
                            f"[{orig_url}] 路徑不一致：網址為 {parsed_mirror.decoded_path!r}，"
                            f"中繼資料為 {meta.path!r}"
                        )
                    if meta.revision != parsed_mirror.revision:
                        entry_errors.append(
                            f"[{orig_url}] 版本不一致：網址為 {parsed_mirror.revision}，"
                            f"中繼資料為 {meta.revision}"
                        )
                    if model is not None:
                        if model.size != meta.size:
                            entry_errors.append(
                                f"[{orig_url}] 檔案大小不一致：models_full.json 為 {model.size} bytes，"
                                f"中繼資料為 {meta.size} bytes"
                            )
                        if model.sha256 != meta.sha256:
                            entry_errors.append(
                                f"[{orig_url}] SHA256 不一致：models_full.json 為 {model.sha256}，"
                                f"中繼資料為 {meta.sha256}"
                            )

        if entry_errors:
            errors.extend(entry_errors)
        else:
            assert model is not None
            verified_count += 1
            verified_bytes += model.size

    if errors:
        print(f"驗證失敗：共發現 {len(errors)} 項錯誤。", file=sys.stderr)
        for idx, err in enumerate(errors, start=1):
            print(f"  {idx}. {err}", file=sys.stderr)
        print(
            f"統計：通過 {verified_count} / {total_mirrors} 個備援檔案，"
            f"通過檔案總大小 {verified_bytes:,} bytes（{verified_bytes} bytes）。",
            file=sys.stderr,
        )
        return 1

    print(
        f"驗證通過：共 {verified_count} 個備援檔案（對應來源共 {len(models_by_url)} 筆），"
        f"總大小 {verified_bytes:,} bytes（{verified_bytes} bytes）。"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
