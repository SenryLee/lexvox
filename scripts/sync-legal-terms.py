#!/usr/bin/env python3
"""Sync and compile SenryLee/chinese-legal-terms at a locked commit into assets/lexicon/.

Spec reference: docs/spec.md §6.1 & §6.2.
License of upstream corpus: CC BY 4.0 (see LICENSE and NOTICE).
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from collections import OrderedDict
from pathlib import Path

UPSTREAM_URL = "https://github.com/SenryLee/chinese-legal-terms"
LOCKED_COMMIT = "37352d1779674a19acf97bac227286ad1d35d42f"

SECTOR_ORDER = [
    "民法",
    "民事诉讼法",
    "刑法",
    "刑事诉讼法",
    "行政法与行政诉讼法",
    "证据法",
    "诉讼文书与庭审",
    "仲裁",
    "执行",
    "审判诉讼",
    "知识产权",
    "房地产法",
    "劳动法",
    "国际经济法",
    "司法鉴定",
    "法学理论",
    "综合",
]


def load_md_terms(path: Path) -> list[str]:
    terms: list[str] = []
    with path.open("r", encoding="utf-8") as fp:
        for raw in fp:
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            terms.append(line)
    return terms


def compile_lexicon(src_dir: Path, out_dir: Path, commit: str) -> dict[str, object]:
    out_dir.mkdir(parents=True, exist_ok=True)

    # Copy LICENSE and NOTICE verbatim for CC BY 4.0 compliance.
    for meta_file in ("LICENSE", "NOTICE"):
        src = src_dir / meta_file
        if not src.is_file():
            raise FileNotFoundError(f"Missing required upstream file: {src}")
        shutil.copy2(src, out_dir / meta_file)

    term_sectors: dict[str, list[str]] = OrderedDict()
    sector_counts: list[tuple[str, int]] = []

    for sector in SECTOR_ORDER:
        md_path = src_dir / f"{sector}.md"
        if not md_path.is_file():
            raise FileNotFoundError(f"Missing sector markdown file: {md_path}")
        terms = load_md_terms(md_path)
        sector_counts.append((sector, len(terms)))
        for term in terms:
            sectors = term_sectors.setdefault(term, [])
            if sector not in sectors:
                sectors.append(sector)

    # Verify against 全部词条.md so nothing is silently dropped.
    full_path = src_dir / "全部词条.md"
    full_terms = set(load_md_terms(full_path))
    sector_union = set(term_sectors.keys())
    if full_terms != sector_union:
        only_full = sorted(full_terms - sector_union)
        only_sectors = sorted(sector_union - full_terms)
        raise ValueError(
            f"Mismatch between 全部词条.md ({len(full_terms)}) and 17 sectors ({len(sector_union)}): "
            f"only_full={only_full[:5]}, only_sectors={only_sectors[:5]}"
        )

    tsv_path = out_dir / "legal-terms.tsv"
    with tsv_path.open("w", encoding="utf-8", newline="\n") as fp:
        fp.write("# term\tsectors\n")
        for term, sectors in term_sectors.items():
            fp.write(f"{term}\t{','.join(sectors)}\n")

    tsv_size = tsv_path.stat().st_size
    readme_lines = [
        "# LexVox 内置法律词库数据说明",
        "",
        "本目录包含由 `scripts/sync-legal-terms.py` 从负责人开源词库同步、清洗并编译生成的法律词条资源（对应 `docs/spec.md` §6.1 / §6.2）。",
        "",
        "## 来源与署名（CC BY 4.0）",
        "",
        "- **作者**：SenryLee（https://github.com/SenryLee）",
        f"- **上游仓库**：{UPSTREAM_URL}",
        f"- **锁定提交**：`{commit}`",
        "- **许可证**：**Creative Commons Attribution 4.0 International (CC BY 4.0)**（以本目录 `LICENSE` 与 `NOTICE` 为准；上游 `README.md` 文件说明处曾误写 MIT，按 `docs/spec.md` §6.1 口径以 `LICENSE` 为准）",
        "- **署名要求**：再分发、修改或集成时须保留作者署名、来源链接与修改说明（详见本目录 `NOTICE` 与 `LICENSE`）。",
        "",
        "## 规模与文件说明",
        "",
        f"- **去重词条总数**：**{len(term_sectors):,}** 词（覆盖 **{len(SECTOR_ORDER)}** 个法律板块，与上游 `全部词条.md` 集合完全一致）",
        f"- **编译产物**：`legal-terms.tsv`（UTF-8 TSV，每行 `词条<TAB>逗号分隔板块`，体积 **{tsv_size:,} 字节 / {tsv_size / 1024:.1f} KiB**，已直接入 git 便于离线可复现构建）",
        "- **许可文件**：`LICENSE`、`NOTICE`（原样随库保留）",
        "",
        "### 各板块原始词条数",
        "",
        "| 板块 | 词条数 |",
        "|---|---:|",
    ]
    for sector, count in sector_counts:
        readme_lines.append(f"| {sector} | {count:,} |")

    readme_lines.extend(
        [
            "",
            "## 对上游数据的清洗与运行时规范化说明（CC BY 4.0 修改声明）",
            "",
            "1. **格式编译**：去除各板块 Markdown 首行标题与空行，合并 17 个板块为单一去重表 `legal-terms.tsv` 并保留每个词条所属板块列表。",
            "2. **运行时法定用语规范层（不篡改 `legal-terms.tsv` 原始 23,762 词盘点）**：",
            "   - 核查上游 `37352d17` 时发现，`知识产权.md` 单独收录了非《民法典》法定写法的「赠予」，而法定写法「赠与」仅出现在「赠与合同」「赠与合同纠纷」等复合词中；类似情形还存在「撤消」（与「撤销」并存）、「遗赠抚养协议」（与「遗赠扶养协议」并存）。",
            "   - 为满足《民法典》等法定文书规范与 `docs/spec.md` §6.5 防误伤要求，`lexvox-lexicon` 在加载 `legal-terms.tsv` 时叠加一层可审计的法定用语规范层：补充「赠与」「订立」等法定规范词条入对应板块，并将「赠予」「撤消」「遗赠抚养协议」等已知非规范异形标为变体（在法律语境下允许纠向法定规范词，在日常非法律语境下受短词保护或黑名单约束不改）。",
            "",
            "## 可复现同步命令",
            "",
            "```bash",
            f"python3 scripts/sync-legal-terms.py --source-dir /path/to/chinese-legal-terms --commit {commit}",
            "```",
            "",
        ]
    )
    (out_dir / "README.md").write_text("\n".join(readme_lines), encoding="utf-8")

    return {
        "term_count": len(term_sectors),
        "sector_count": len(SECTOR_ORDER),
        "tsv_size": tsv_size,
        "commit": commit,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Compile chinese-legal-terms into assets/lexicon/")
    parser.add_argument(
        "--source-dir",
        type=Path,
        default=None,
        help="Existing local clone of chinese-legal-terms (if omitted, clones upstream at locked commit).",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=Path(__file__).resolve().parent.parent / "assets" / "lexicon",
    )
    parser.add_argument("--commit", default=LOCKED_COMMIT)
    args = parser.parse_args()

    if args.source_dir is not None:
        info = compile_lexicon(args.source_dir, args.out_dir, args.commit)
        print(f"Compiled {info['term_count']} terms across {info['sector_count']} sectors ({info['tsv_size']} bytes).")
        return 0

    with tempfile.TemporaryDirectory(prefix="lexvox-legal-terms-") as tmp:
        clone_dir = Path(tmp) / "repo"
        subprocess.run(["git", "clone", "--depth", "1", UPSTREAM_URL, str(clone_dir)], check=True)
        head = subprocess.check_output(["git", "-C", str(clone_dir), "rev-parse", "HEAD"], text=True).strip()
        if head != args.commit:
            subprocess.run(["git", "-C", str(clone_dir), "fetch", "--depth", "1", "origin", args.commit], check=True)
            subprocess.run(["git", "-C", str(clone_dir), "checkout", args.commit], check=True)
        info = compile_lexicon(clone_dir, args.out_dir, args.commit)
        print(f"Compiled {info['term_count']} terms across {info['sector_count']} sectors ({info['tsv_size']} bytes).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
