# The tables of the table lookup engine

Each file is a table in the `.cin` format, in UTF-8, made by `make_tables.py` from the [OpenVanilla](https://github.com/openvanilla/openvanilla/tree/master/DataTables) project's `DataTables` at the commit in the file's head; Cangjie's fifth generation comes from its inventor's own site. No other source is used. Why these: ADR-0228.

| File | Input method | OpenVanilla's file | Licence |
|---|---|---|---|
| `cangjie3.cin` | Cangjie, third generation (倉頡三代), the characters of Big-5 | `tcj.cin` 1.0, by Chao Wei-Lun (趙惟倫), 1999 | GNU General Public License: its head says "GPL", no version |
| `cangjie5.cin` | Cangjie, fifth generation (倉頡五代), the characters of Big-5 | none: [`linuxcjbig5.zip`](http://cbflabs.com/upfile/135/linuxcjbig5.zip) of 2002, on [the page of Chu Bong-Foo's studio](http://cbflabs.com/index.php?id=135) | none stated with it, see below |
| `array30.cin` | Array, 30 keys (行列30), v2026-1.11 with its short codes | `array30.cin`, `array-shortcode.cin`, by Yeh Kuang-Che (葉光哲, "gontera") | Array Input Method Public License, see below |
| `array40.cin` | Array, 40 keys (行列40), the older layout, the characters of Big-5 | `array40.cin` 0.15, by Yeh Kuang-Che | Array Input Method Public License |

**Array** (行列輸入法) was invented by Liao Ming-Te (廖明德, 1952-2026), who put it under the [Array Input Method Public License](https://array.com.tw/company/array_license.pdf) (24 November 2010, last revised 5 July 2013). It covers "all mapping tables and related information for Array Input Method" and gives everyone a perpetual, worldwide, irrevocable copyright licence, free of charge, to reproduce them, make derivative works, sublicense and distribute; and it states that there are no patents and will be none. Its one condition is that who offers a warranty or support does so in their own name and holds the inventor harmless. The GPL allows that condition (version 3, section 7f). Neither file names a licence itself; `array30.cin` names its home, [gontera/array30](https://github.com/gontera/array30), where its editor keeps it up to date (OpenVanilla's is the same, compared 2026-12-25), and which [keeps an earlier statement of the inventor's](https://github.com/gontera/array30/wiki); OpenVanilla's `lookup-array30.cin`, an earlier release of the table, says it is "publicly licensed as the original files are, or by the GNU General Public License version 2 or later".

**Cangjie** (倉頡輸入法) was invented by Chu Bong-Foo (朱邦復, 1937-2026), who [gave up its patent in 1982](https://en.wikipedia.org/wiki/Cangjie_input_method) so that everyone may use it. The table of the fifth generation is the one his studio offers for Linux ("supplied by Mr. Chu, 2002/08/15"). Its head says 「此源碼表完整放出，以方便個人修改」: "this source table is released in full, to make it easy for people to modify". It names no licence. The foot of the studio's web pages says that the site's material may be copied with its source named, not for commercial gain; Warpine's maintainer reads that as being about the web pages, not the table (ADR-0228, addendum of 2026-12-27). Who needs more certainty than that leaves `cangjie5.wap` out: nothing else depends on it.

## Not here

Array's list of phrases (ADR-0228), and characters of the studio's own fonts, which have no Unicode. A table of your own makes a package as well, in `apps/tableinput`:

```bash
make own-package TABLE=/path/to/my.cin ID=org.example.mine NAME="My table" MODE=My
```
