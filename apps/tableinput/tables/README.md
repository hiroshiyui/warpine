# The tables of the table lookup engine

Each file is a table in the `.cin` format, in UTF-8, made by `make_tables.py` from the [OpenVanilla](https://github.com/openvanilla/openvanilla/tree/master/DataTables) project's `DataTables` at the commit in the file's head. No other source is used. Why these: ADR-0228.

| File | Input method | OpenVanilla's file | Licence |
|---|---|---|---|
| `cangjie3.cin` | Cangjie, third generation (倉頡三代), the characters of Big-5 | `tcj.cin` 1.0, by Chao Wei-Lun (趙惟倫), 1999 | GNU General Public License: its head says "GPL", no version |
| `array30.cin` | Array, 30 keys (行列30), v2026-1.11 with its short codes | `array30.cin`, `array-shortcode.cin`, by Yeh Kuang-Che (葉光哲, "gontera") | see below |

**Array** (行列輸入法) was invented by Liao Ming-Te (廖明德, 1952-2026). His statement, [kept with the editor's tables](https://github.com/gontera/array30/wiki), licenses "the method itself and its code tables" for free to the makers of Chinese systems, for any such system, without a contract, a fee or a notice to him. **`array30.cin` itself states no licence:** its head names its editor's site, where that statement is. That the statement covers the editor's tables, which are made from the inventor's own, is Warpine's reading. OpenVanilla's `lookup-array30.cin`, an earlier release of the 30-key table, says it is "publicly licensed as the original files are, or by the GNU General Public License version 2 or later". Array's list of phrases is not here: it is given only for the writing of Array input methods.

## Not here

Array with 40 keys: its file names no licence. Cangjie's fifth generation: OpenVanilla's `cj5.cin` names no licence, and OpenVanilla's own does not cover its tables, so Warpine does not pass it on. A user can make a package of it for themselves, in `apps/tableinput`:

```bash
make own-package TABLE=/path/to/cj5.cin ID=org.example.cangjie5 NAME="Cangjie 5" MODE=倉5
```
