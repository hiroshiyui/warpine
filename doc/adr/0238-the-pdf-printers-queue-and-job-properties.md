# ADR-0238: The PDF printer's queue and job properties

## Status

Accepted (2026-12-27)

## Context

ADR-0202 gave Warpine one printer, which writes PDF files. A program could print on it only by opening `DevOpenDC` without a queue or with the name `PDF`, on A4 paper. Programs that look for a printer first were told there is none:

- a print dialog lists the queues (`SplEnumQueue`), shows each one's comment, and prints with the driver's name and job properties found there (`PRQINFO3.pszDriverName`, `pDriverData`);
- "Job properties" and "Page setup" call `DevPostDeviceModes`, which shows the driver's dialog and gives back a `DRIVDATA`, passed to `DevOpenDC` in `DEVOPENSTRUC.pdriv`;
- the page sizes a printer has come from `DevQueryHardcopyCaps`;
- a program that makes its printer data itself gives it to the spooler (`SplQmOpen` … `SplQmWrite`) or to the driver (`DEVESC_RAWDATA`).

The sources are IBM's *Presentation Manager Programming Reference* and *Guide* (the Toolkit 4.5 books) and the structures of Open Watcom's `<pmspl.h>` and `<pmdev.h>` (`doc/sources.md`).

Paper is a matter of place: the United States and a few others write on Letter, everybody else on A4 (CLDR's `measurementData`).
It is one more aspect of the user's locale, as glibc's `LC_PAPER` is, and like the others it is not to follow from the language (ADR-0233).

## Decision

1. **One queue, one printer.**
   The queue `PDF` prints on the printer `PDF` at the port `PDF`, with the driver `PDF` for the device `Warpine PDF Printer` and the queue processor `PMPRINT`.
   It is the default queue (`PRQ3_TYPE_APPDEFAULT`; `PrfQueryProfileString` for `PM_SPOOLER` / `QUEUE` and `PRINTER` answers `PDF;` unless the profile says otherwise).
   The enumerations and queries write these records at the program's width, their strings after them in the program's buffer, by one handler for both widths.
2. **A job is printed the moment it is complete.** Its PDF file is written during `DEVESC_ENDDOC`, so the queue never holds a job:
   `cJobs` is 0 and levels 4 and 7 list none. There is no pausing, holding or deleting of jobs, and nothing to administer: the calls that would are not there.
3. **Job properties** are the paper and its orientation. They travel in a `DRIVDATA` of version 1 whose general data is Warpine's own:
   a mark, the paper's number, the orientation; 48 bytes, without pointers, alike at both widths.
   A program may keep it in a file, so the numbers never change their meaning.
   Data that is not Warpine's fails the call (`PMERR_INV_DRIVER_DATA`); data all zeroes past its length counts as none given.
4. **The papers** are A3, A4, A5, B5 (JIS), Letter, Legal and Tabloid, upright or lying, still at 96 pels an inch and printable to the edge. A printer DC's page has its size; `DevQueryCaps` and `DevQueryHardcopyCaps` tell it.
5. **`DevPostDeviceModes`** gives the size of the data, the defaults (`DPDM_QUERYJOBPROP`), or shows the dialog (`DPDM_POSTJOBPROP`):
   a standard dialog of Warpine's (`pm_stddlg.rs`), in the user's language, over the program's active window.
   Cancel leaves the program's data as it was, as the reference says ("possibly unchanged"). The printer itself has nothing to set (`DPDM_CHANGEPROP`:
   `DPDM_NONE`).
6. **The default paper is a setting of its own:** `locale.paper`, `--paper`, `WARPINE_PAPER` (factor III, configuration in the environment); without it, the region's.
7. **`OD_INFO` for the printer** (the driver or the port named `PDF`) opens an information context with the printer's values, not the display's.
   The display's is opened with no driver or `DISPLAY`; another driver name is `PMERR_INV_DRIVER_NAME`, where it used to be taken for the display.
8. **Raw data** (`SplQmWrite`, `DEVESC_RAWDATA`) is written as it is: the PDF printer cannot turn another printer's language into pages.
   The file's name ends in `.PDF` when it begins as one, else in `.PRN`. It is bounded as the pages are.
   A job of a printer DC that got raw data is that data alone:
   pages finished before are left out, with a warning in the log, and `DEVESC_NEWFRAME` after it makes none (the reference wants raw data on pages of its own; a PDF file has no place for another printer's language).
   A queue is opened for raw data only: the spool format of `PM_Q_STD` is not published.
9. **The Text Editor** has File > Job properties, and prints with them.

## Consequences

- Print dialogs find a printer, and page setup works, in 32-bit and WE programs.
- The spooler's calls for WE programs leave the boundary's copies (`we_sized.rs`) for native handlers (`we_native.rs`): a record's pointers must name the program's buffer.
- Not built (doc/TODOs.md):
  text and lines in the PDF file as such (round 75), other resolutions, margins, copies, several pages on a sheet; jobs that wait; more queues; host printers; `DevQueryDeviceNames`, `DevPostEscape` and the job calls.
- Unverified choices (doc/unverified.md):
  the names, the list of papers and their order, `DevQueryHardcopyCaps` giving every form in the DC's orientation, the error for each wrong argument, zeroed job properties taken as none, `PM_Q_STD` refused, a raw job's file name.
- Tests: `print_forms.rs`'s and `spl_records.rs`'s unit tests, the fuzz target `print_forms` (a `DRIVDATA` is the program's data), `pm_printer_test` (as a WE program too), `pm_print_test`, `pm_stddlg_test`, `we_pm_test` and `we_places`.
