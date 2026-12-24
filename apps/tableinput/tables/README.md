# The tables of the table lookup engine

Each file is a table in the `.cin` format, in UTF-8, made by `make_tables.py` from the [OpenVanilla](https://github.com/openvanilla/openvanilla/tree/master/DataTables) project's `DataTables` at the commit in the file's head. No other source is used. Why these: ADR-0228.

| File | Input method | OpenVanilla's file | Licence |
|---|---|---|---|
| `cangjie3.cin` | Cangjie, third generation (倉頡三代), the characters of Big-5 | `tcj.cin` 1.0, by Chao Wei-Lun (趙惟倫), 1999 | GNU General Public License: its head says "GPL", no version |
| `array30.cin` | Array, 30 keys (行列30), v2026-1.11 with its short codes | `array30.cin`, `array-shortcode.cin`, by Yeh Kuang-Che (葉光哲, "gontera") | Array Input Method Public License, see below |

**Array** (行列輸入法) was invented by Liao Ming-Te (廖明德, 1952-2026), who put it under the [Array Input Method Public License](https://array.com.tw/company/array_license.pdf) (24 November 2010, last revised 5 July 2013). It covers "all mapping tables and related information for Array Input Method" and gives everyone a perpetual, worldwide, irrevocable copyright licence, free of charge, to reproduce them, make derivative works, sublicense and distribute; and it states that there are no patents and will be none. Its one condition is that who offers a warranty or support does so in their own name and holds the inventor harmless. The GPL allows that condition (version 3, section 7f). `array30.cin` itself names no licence, only its editor's site, which [keeps an earlier statement of the inventor's](https://github.com/gontera/array30/wiki); OpenVanilla's `lookup-array30.cin`, an earlier release of the table, says it is "publicly licensed as the original files are, or by the GNU General Public License version 2 or later".

## Not here

Array with 40 keys, and Array's list of phrases (the licence would allow both; ADR-0228). Cangjie's fifth generation: OpenVanilla's `cj5.cin` names no licence, and OpenVanilla's own does not cover its tables, so Warpine does not pass it on. A user can make a package of it for themselves, in `apps/tableinput`:

```bash
make own-package TABLE=/path/to/cj5.cin ID=org.example.cangjie5 NAME="Cangjie 5" MODE=倉5
```
