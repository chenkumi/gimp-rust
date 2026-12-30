"""把建好的濾鏡打包成可安裝的套件:python package.py examples/fast-blur"""

import sys
import zipfile
from pathlib import Path

root = Path(__file__).resolve().parent
crate = Path(sys.argv[1]).resolve()
name = crate.name.replace("-", "_")
out = root / "target" / f"{crate.name}.zip"
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    z.write(crate / "manifest.toml", "manifest.toml")
    z.write(root / "target/wasm32-unknown-unknown/release" / f"{name}.wasm", "filter.wasm")
    if (translation := crate / "i18n/zh_TW.tsv").exists():
        z.write(translation, "i18n/zh_TW.tsv")
print(out)
