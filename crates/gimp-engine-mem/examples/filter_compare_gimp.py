# 在 gimp-console 裡執行(見 filter_compare.rs):開 COMPARE_DIR 裡的每個 XCF,套用非破壞性濾鏡後匯出 PNG。
import glob
import os

from gi.repository import Gimp, Gio

folder = os.environ["COMPARE_DIR"]
for path in sorted(glob.glob(os.path.join(folder, "*.xcf"))):
    stem = os.path.splitext(os.path.basename(path))[0]
    try:
        image = Gimp.file_load(Gimp.RunMode.NONINTERACTIVE, Gio.File.new_for_path(path))
        layer = image.get_layers()[0]
        count = len(layer.get_filters())
        if not stem.startswith("none") and count == 0:
            print("dropped", stem)
        else:
            layer.merge_filters()
            out = Gio.File.new_for_path(os.path.join(folder, stem + ".gimp.png"))
            Gimp.file_save(Gimp.RunMode.NONINTERACTIVE, image, out, None)
        image.delete()
    except Exception as error:
        print("error", stem, error)
