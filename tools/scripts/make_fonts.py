"""Makes the modern desktop's fonts (docs/AD12-Look.md) from the DejaVu fonts.

Usage: py -I tools/scripts/make_fonts.py <directory holding DejaVuSans.ttf and DejaVuSansMono.ttf>

Writes tools/fonts/Sans.TTF and tools/fonts/Mono.TTF: DejaVu Sans and DejaVu Sans Mono cut to
printable ASCII (U+0020 to U+007E), the coverage of the text service, without hinting, so each
stays far below the 1 MiB the kernel accepts and the file service's 64 KiB. matplotlib ships both
under mpl-data/fonts/ttf. Their licence (Bitstream Vera and Arev terms, DejaVu changes in the public
domain) is tools/fonts/LICENSE-DejaVu.txt; it allows redistribution and modification of fonts
whose names contain neither "Bitstream" nor "Vera". Needs fontTools.
"""
import os
import sys

from fontTools import subset

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, '..', 'fonts')


def main():
    src = sys.argv[1]
    for name, out in (('DejaVuSans.ttf', 'Sans.TTF'), ('DejaVuSansMono.ttf', 'Mono.TTF')):
        opts = subset.Options()
        opts.hinting = False
        opts.desubroutinize = True
        opts.layout_features = []
        opts.name_IDs = ['*']
        opts.notdef_outline = True
        font = subset.load_font(os.path.join(src, name), opts)
        s = subset.Subsetter(opts)
        s.populate(unicodes=range(0x20, 0x7F))
        s.subset(font)
        path = os.path.join(OUT, out)
        subset.save_font(font, path, opts)
        print(f'{out}: {os.path.getsize(path)} bytes')


if __name__ == '__main__':
    main()
