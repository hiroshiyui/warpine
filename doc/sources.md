# Sources

Warpine follows a near-clean-room policy:
API behaviour comes from public documentation and from what programs built with Open Watcom observe, never from IBM binaries or their disassembly; each API is a functionally equivalent implementation of its public specification (ADR-0004 addendum).
This page lists every public source Warpine's behaviour, formats and look are taken from; the [README](../README.md#sources) names the main ones.
A source used for a new feature is added here, and named in its ADR.

**IBM's documentation**
- [IBM OS/2 Toolkit Documentation](https://www.edm2.com/index.php/IBM_OS/2_Toolkit_Documentation), [Device Driver Development Kit](https://www.edm2.com/index.php/IBM_OS/2_Device_Driver_Development_Kit) and [list of related books](https://www.edm2.com/index.php/List_of_OS/2_Software_Development_Related_Books) (EDM/2) — the primary description of API semantics.
- [IBM Toolkit 4.5 books on os2.kr](https://www.os2.kr/komh/os2books/os2tk45/) — the Toolkit 4.5 references as HTML; the Warp 4 dates of the chart.
- The Toolkit 4.5 *Control Program Reference* on `DosQueryFSAttach`:
  [parameters](https://www.os2.kr/komh/os2books/os2tk45/cp1/1185_L2H_DosQueryFSAttachPara.html), its return codes and remarks (the pages before and after it), and EDM/2's [page](https://www.edm2.com/index.php/DosQueryFSAttach) — the three levels, and lists that count from 1.
- The Toolkit 4.5 *Presentation Manager Guide and Reference* ([calls](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2),
  [messages](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3), [volumes 1](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1),
  [4](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4) and [5](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm5)):
  the errors, messages and order of PMWIN and the controls (ADR-0249).
- The Toolkit 4.5 *Control Program Programming Reference* ([pages](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1)) and its [addendum](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/addendum),
  read whole for each kernel call's errors, limits and remarks (ADR-0247, `targets/call_errors.toml`).
  Sessions:
  [`DosStartSession`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/1790_L2_DosStartSession.html),
  [`DosSelectSession`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/1526_L2_DosSelectSession.html),
  [`DosSetSession`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/1744_L2_DosSetSession.html),
  [`DosStopSession`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/1812_L2_DosStopSession.html), and in the [Guide](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp2) `STARTDATA` (pages 531 to 552) and `STATUSDATA` (553 to 556).
  Priorities:
  the Guide's third part ([pages](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp3) 090 and 108), and [`DosGetInfoBlocks`'s example](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/626_L2H_DosGetInfoBlocksExam.html).
- The *PM Guide and Reference* on files and objects that the source of a drag handles itself (ADR-0249):
  [`DrgDragFiles`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/212_L2_DrgDragFiles.html), [`DM_RENDERFILE`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1249_L3_DM_RENDERFILE.html), [`DM_FILERENDERED`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1213_L3_DM_FILERENDERED.html),
  [`DM_DISCARDOBJECT`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1110_L3_DM_DISCARDOBJECT.html), [`DM_PRINTOBJECT`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1222_L3_DM_PRINTOBJECT.html), [`PRINTDEST`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/836_L2_PRINTDEST.html),
  the [OS/2 file](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1388_L3_OS2FileRenderingMech.html) and [print](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1399_L3_PrintRenderingMechan.html) rendering mechanisms, and [native rendering](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1423_L4_NativeRenderingMecha.html).
- How often a process holds a shared block (ADR-0049):
  the *Control Program Guide and Reference*'s [`DosFreeMem`](https://www.os2.kr/komh/os2books/os2tk45/cp1/547_L2H_DosFreeMemRemarks.html) and [`DosGetSharedMem`](https://www.os2.kr/komh/os2books/os2tk45/cp1/666_L2_DosGetSharedMem.html);
  the PM Guide on dynamic data exchange:
  [shared memory objects](https://www.os2.kr/komh/os2books/os2tk45/pm4/1461_L3_SharedMemoryObject.html), [creating one](https://www.os2.kr/komh/os2books/os2tk45/pm4/1473_L3_CreatingaSharedMemor.html), the [client](https://www.os2.kr/komh/os2books/os2tk45/pm4/1482_L3_ClientApplicationSam.html) and [server](https://www.os2.kr/komh/os2books/os2tk45/pm4/1483_L3_ServerApplicationSam.html) samples;
  the redbook GG24-3774 on [shared memory](https://www.os2.kr/komh/os2books/gg243774/338_L3_SharedMemory.html) (os2.kr).
- [OS/2 manuals on bitsavers](https://bitsavers.org/pdf/ibm/pc/os2/) — the OS/2 2.0 Technical Library, the Warp 3 *PM Programming Reference*, the *Debugging Handbook* and the 1.x *Programmer's Reference*:
  the chart's dates ([`doc/compat/SOURCES.md`](compat/SOURCES.md), [ADR-0033](adr/0033-generated-compatibility-chart.md)).
- [IBM OS/2 Warp 4 Toolkit Documents 1](https://archive.org/details/ToolkitDocs1) (Internet Archive,
  reprinted with IBM's permission) — the SOM and Workplace Shell guides and references (among them `wpQueryAssociatedProgram`'s `*pulHowMatched` 0, `wpAddFileMenuPage`, `wpSetFldrAttr` / `wpQueryFldrAttr`,
  Warp 4's `wpSetFldrBackground` / `wpQueryFldrBackground`, `wpQueryFldrSortClass` / `wpSetFldrSortClass`, `wpQueryFldrSort`'s views, `CLASSFIELDINFO`'s `pfnSort` and `pfnCompare`'s `StringCompare`,
  the folder pages' methods and the `ICONVIEW=` / `BACKGROUND=` setup keys, ADR-0144 addenda 2026-12-16;
  `PFNOWNDRW` / `PFNCOMPARE`'s arguments and `CMP_EQUAL` / `CMP_GREATER` / `CMP_LESS`, the `CRITERIA` record, `wpQueryFldrDetailsClass` / `wpSetFldrDetailsClass` and `DETAILSCLASS=`, round eight S2;
  `TREEVIEW=`'s and `DETAILSVIEW=`'s values and defaults, `ICONVIEW=INVISIBLE`, `ICONFONT=` / `TREEFONT=` / `DETAILSFONT=`, `wpAddFolderView2Page` / `wpAddFolderView3Page`, round eight S3; `PAGEINFO.usSettingsFlags`' `SETTINGS_PAGE_NUMBERS`,
  round eight S4).
- The *Control Program Programming Guide*'s [`.KEYPHRASES`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp2/880_L4_TheKEYPHRASESStandar.html) and [`.HISTORY`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp2/876_L4_TheHISTORYStandardEx.html) standard EAs (ASCII entries of a multi-value field;
  "PERSON ACTION DATE", entries added when the user decides) — round eight S4.
- [SOMobjects Developer's Toolkit Books 3.0](https://archive.org/details/SOMobjectsDevelopersToolkitBooks/),
  the [OS/390 V2R10 SOMobjects library](https://web.archive.org/web/20140106003410/http://www-03.ibm.com/systems/z/os/zos/library/bkserv/os390_r10pdf/#som),
  the [OS/2 2.0 *SOM Guide and Reference*](https://archive.org/details/os2-2.0-som-1991) and the [*SOMobjects Base Toolkit Quick Reference*](https://archive.org/details/manualzz-id-40748) — SOM's kernel,
  initializers and Interface Repository (ADR-0145).
- [IBM OS/2 Developer's Toolkit 4.5](https://github.com/bitwiseworks/os2tk45) (an unofficial copy) — read only, at a pinned commit:
  the SOM root classes' layouts ([ADR-0072](adr/0072-som-root-class-layouts-from-the-toolkit.md)) and [`wpobject.h`](https://github.com/bitwiseworks/os2tk45/blob/master/h/wpobject.h)'s `RC_DROP_*` values.
- [OS/2 Site — INF collection](https://www.os2site.com/sw/info/inf/index.html) — the *Command Reference* and *Control Program Guide and Reference* as INF files, read with Warpine's INF reader (ADR-0132); kept locally, cited only.
  The CONFIG.SYS statements `COUNTRY = nnn[,[drive][path]filename]` and `CODEPAGE = xxx[,yyy]` (panels 128 and 121) that ADR-0204 reads.
- The Toolkit 4.5 *Resource Compiler* reference's [`ASSOCTABLE` statement](https://www.os2.kr/komh/os2books/os2tk45/rc16/014_L3_ASSOCTABLEStatement.html) (os2.kr) — the statement's syntax and meaning:
  an id, load and memory options, a code page, and entries of an association name, a file-match string, `EAF_*` flags and an icon file; written to the resources and to the `.ASSOC` extended attribute (the last table only).
  It gives neither the compiled layout nor a resource type ([ADR-0099](adr/0099-os2rc-resource-compiler.md) addendum 2026-12-16).
- **Help text a program makes, and the help window's buttons** (ADR-0254):
  the *IPF Programming Guide* on [dynamic data formatting](https://www.os2.kr/komh/os2books/os2tk45/ipfref/260_L2_DDFandOnlineHelp.html) and [`:ddf.`](https://www.os2.kr/komh/os2books/os2tk45/ipfref/184_L2_ddfDynamicDataFormat.html),
  [push buttons](https://www.os2.kr/komh/os2books/os2tk45/ipfref/067_L2_PushButtons.html), [`:ctrl.`](https://www.os2.kr/komh/os2books/os2tk45/ipfref/182_L2_ctrlControlArea.html) and [`:pbutton.`](https://www.os2.kr/komh/os2books/os2tk45/ipfref/208_L2_pbuttonPushButton.html), [`:docprof.`](https://www.os2.kr/komh/os2books/os2tk45/ipfref/186_L2_docprofDocumentProfi.html),
  [`HELPINIT`](https://www.os2.kr/komh/os2books/os2tk45/ipfref/230_L3_InitializingtheHELPI.html), [a menu bar of the program's own](https://www.os2.kr/komh/os2books/os2tk45/ipfref/243_L3_ACustomizedMenuBar.html) and communication objects ([what they are](https://www.os2.kr/komh/os2books/os2tk45/ipfref/248_L2_UnderstandingCommuni.html), [their chain](https://www.os2.kr/komh/os2books/os2tk45/ipfref/250_L3_TheCommunicationChai.html));
  the PM Reference's example of [`DdfInitialize`](https://www.os2.kr/komh/os2books/os2tk45/pm1/622_L2H_DdfInitializeExample.html);
  Free Pascal's [`pmhelp.pas`](https://github.com/fpc/FPCSource/blob/main/rtl/os2/pmhelp.pas) for the ordinals; the Toolkit's [`pmhelp.h` and `hmtailor.h`](https://github.com/bitwiseworks/os2tk45/tree/master/h) for numbers;
  [`HMTAILOR.RC`](https://github.com/OS2World/DEV-SAMPLES-IBM_OS2_2-0_Toolkit/tree/master/IPFC) of the OS/2 2.0 Toolkit; Open Watcom's `wipfc` (`ddf.cpp`, `controls.cpp`, `ctrl.cpp`, `ctrlgrp.cpp`, `ctrlbtn.cpp`, `docprof.cpp`, `hn.cpp`) for the layout of the control area in the file.
- IBM's *IPF Programming Guide* on help tables ([in memory](https://www.os2.kr/komh/os2books/os2tk45/ipfref/228_L4_DefiningHelpTablesin.html), [as resources](https://www.os2.kr/komh/os2books/os2tk45/ipfref/229_L4_DefiningHelpTablesas.html),
  [child windows](https://www.os2.kr/komh/os2books/os2tk45/ipfref/237_L3_ProcessingHelpReques.html)) and the PM Reference's [HELPTABLE](https://www.os2.kr/komh/os2books/os2tk45/pm4/571_L2_HELPTABLE.html),
  [HELPSUBTABLE](https://www.os2.kr/komh/os2books/os2tk45/pm4/568_L2_HELPSUBTABLE.html),
  [HK_HELP](https://www.os2.kr/komh/os2books/os2tk45/pm4/1554_L4_HK_HELPHelpHook.html) and [the Help item](https://www.os2.kr/komh/os2books/os2tk45/pm4/1608_L4_TheHelpItem.html) (os2.kr);
  IBM's Redbook [GG24-3730](https://www.os2.kr/komh/os2books/gg243730/249_L2_Exercise4MultipleThr.html) on `THREADS=`.

**EDM/2's API pages** — help:
[HM_HELPSUBITEM_NOT_FOUND](https://www.edm2.com/index.php/HM_HELPSUBITEM_NOT_FOUND), [HM_EXT_HELP](https://www.edm2.com/index.php/HM_EXT_HELP), [HM_EXT_HELP_UNDEFINED](https://www.edm2.com/index.php/HM_EXT_HELP_UNDEFINED),
[HM_KEYS_HELP](https://www.edm2.com/index.php/HM_KEYS_HELP), [HM_QUERY_KEYS_HELP](https://www.edm2.com/index.php/HM_QUERY_KEYS_HELP), [HM_HELP_INDEX](https://www.edm2.com/index.php/HM_HELP_INDEX),
[HM_HELP_CONTENTS](https://www.edm2.com/index.php/HM_HELP_CONTENTS), [HM_SET_ACTIVE_WINDOW](https://www.edm2.com/index.php/HM_SET_ACTIVE_WINDOW), [HM_ERROR](https://www.edm2.com/index.php/HM_ERROR);
windows and programs:
[WinCreateStdWindow](https://www.edm2.com/index.php/WinCreateStdWindow), [WinQuerySysValue](https://www.edm2.com/index.php/WinQuerySysValue), [WinMessageBox](https://www.edm2.com/index.php/WinMessageBox),
[WinMessageBox2](https://www.edm2.com/index.php/WinMessageBox2), [WinQuerySessionTitle](https://www.edm2.com/index.php/WinQuerySessionTitle), [WinQueryTaskTitle](https://www.edm2.com/index.php/WinQueryTaskTitle),
[WinQueryTaskSizePos](https://www.edm2.com/index.php/WinQueryTaskSizePos), [WinStartApp](https://www.edm2.com/index.php/WinStartApp), [SAF](https://www.edm2.com/index.php/SAF), [PROGDETAILS](https://www.edm2.com/index.php/PROGDETAILS);
menus:
[MM_SETITEM](https://www.edm2.com/index.php/MM_SETITEM), [MM_SETITEMHANDLE](https://www.edm2.com/index.php/MM_SETITEMHANDLE), [MM_SELECTITEM](https://www.edm2.com/index.php/MM_SELECTITEM),
[MM_QUERYITEMRECT](https://www.edm2.com/index.php/MM_QUERYITEMRECT), [MM_QUERYSELITEMID](https://www.edm2.com/index.php/MM_QUERYSELITEMID), [MM_QUERYDEFAULTITEMID](https://www.edm2.com/index.php/MM_QUERYDEFAULTITEMID),
[MM_SETDEFAULTITEMID](https://www.edm2.com/index.php/MM_SETDEFAULTITEMID);
drag and drop and dialogs:
[DrgAcceptDroppedFiles](https://www.edm2.com/index.php/DrgAcceptDroppedFiles), [DM_DRAGFILECOMPLETE](https://www.edm2.com/index.php/DM_DRAGFILECOMPLETE), [DM_DRAGERROR](https://www.edm2.com/index.php/DM_DRAGERROR), [DM_ENDCONVERSATION](https://www.edm2.com/index.php/DM_ENDCONVERSATION), [FDM_ERROR](https://www.edm2.com/index.php/FDM_ERROR); containers:
[GRIDINFO](https://www.edm2.com/index.php/GRIDINFO), [GRIDSQUARE](https://www.edm2.com/index.php/GRIDSQUARE), [CM_SETGRIDINFO](https://www.edm2.com/index.php/CM_SETGRIDINFO), [CM_QUERYGRIDINFO](https://www.edm2.com/index.php/CM_QUERYGRIDINFO), [CN_GRIDRESIZED](https://www.edm2.com/index.php/CN_GRIDRESIZED); text mode:
[KbdStringIn](http://www.edm2.com/index.php/KbdStringIn), [KbdSetCustXt](https://www.edm2.com/index.php/KbdSetCustXt), [KbdSetFgnd](https://www.edm2.com/index.php/KbdSetFgnd), [KbdSetHWID](https://www.edm2.com/index.php/KbdSetHWID),
[KBDHWID](https://www.edm2.com/index.php/KBDHWID), [VioPrtSc](https://www.edm2.com/index.php/VioPrtSc), [VioPrtScToggle](https://www.edm2.com/index.php/VioPrtScToggle), [VIOOVERSCAN](https://www.edm2.com/index.php/VIOOVERSCAN);
MMPM/2:
the [CAPABILITY](https://www.edm2.com/index.php/CAPABILITY) string command; PM:
[WinEnableWindowUpdate](https://www.edm2.com/index.php/WinEnableWindowUpdate), [WinDestroyWindow](https://www.edm2.com/index.php/WinDestroyWindow), [WinFlashWindow](https://www.edm2.com/index.php/WinFlashWindow); GPI:
[GpiBox](https://www.edm2.com/index.php/GpiBox), [GpiSetDefArcParams](https://www.edm2.com/index.php/GpiSetDefArcParams), [GpiQueryDefArcParams](https://www.edm2.com/index.php/GpiQueryDefArcParams),
[GpiSetDefAttrs](https://www.edm2.com/index.php/GpiSetDefAttrs), [GpiQueryDefAttrs](https://www.edm2.com/index.php/GpiQueryDefAttrs), [GpiSetDefViewingLimits](https://www.edm2.com/index.php/GpiSetDefViewingLimits),
[GpiQueryDefViewingLimits](https://www.edm2.com/index.php/GpiQueryDefViewingLimits),
[BITMAPINFOHEADER2](http://www.edm2.com/index.php/BITMAPINFOHEADER2) and [GpiQueryBitmapBits](https://www.edm2.com/index.php/GpiQueryBitmapBits) (round eight P7:
what they leave out of Huffman 1D, 16-bit and compressed bitmaps), Open Watcom's `pmgpi.h` / `pmerr.h` (the pattern-set and set-id calls' prototypes, `PMERR_SETID_IN_USE`, `PMERR_INV_PATTERN_SET_ATTR`; round eight P9:
the segment calls' prototypes, `DM_*`, `GPIT_*` and the segment errors, ADR-0201; round eight P10:
`pmdev.h`'s `DEVESC_*` codes, `DEVOPENSTRUC` and `DEV_OK` for the PDF printer, ADR-0202); menus and MLEs:
[WinCreateWindow](https://www.edm2.com/index.php/WinCreateWindow), [WinCreateMenu](https://www.edm2.com/index.php/WinCreateMenu), [MLM_SETFONT](https://www.edm2.com/index.php/MLM_SETFONT),
[MLM_QUERYFONT](https://www.edm2.com/index.php/MLM_QUERYFONT), [MLM_SETTEXTCOLOR](https://www.edm2.com/index.php/MLM_SETTEXTCOLOR), [MLM_SETBACKCOLOR](https://www.edm2.com/index.php/MLM_SETBACKCOLOR),
[MLM_SETFORMATRECT](https://www.edm2.com/index.php/MLM_SETFORMATRECT), [MLN_PIXVERTOVERFLOW](https://www.edm2.com/index.php/MLN_PIXVERTOVERFLOW),
[the PM Guide's Presentation Parameters](https://www.edm2.com/index.php/PMGuide_-_Presentation_Parameters) and [Message Processing](https://www.edm2.com/index.php/PMGuide_-_Message_Processing) chapters;
[the Config.sys Documentation Project](https://www.edm2.com/index.php?title=CONFIG.SYS_-_Commands#THREADS).

**UI design** — the look Warpine draws (the Warp 3 / Warp 4 mixed style, ADR-0157) is checked against screenshots of real OS/2 systems; only what they show is used, measured pel by pel.
- [Screenshots of OS/2 Warp 3 installing the NetWare Client for OS/2 2.12](https://www.zx.net.nz/netware/client/os2-3-212/) (zxnet) — the reference for Warp 3's PM look:
  frames, title bars, menus (the sunken selection and its padding, ADR-0149 addendum), dialogs, buttons, entry fields, list boxes, scroll bars, notebooks, the desktop and the Workplace Shell's folders and pop-up menus.
- A [screenshot of OS/2 Warp 3](https://en.wikipedia.org/wiki/File:Os2-warp-3.png) (Wikipedia) — the default colours, measured from it (ADR-0149).

**Other sources**
- [Web Content Accessibility Guidelines (WCAG) 2.2](https://www.w3.org/TR/WCAG22/) (W3C) — the primary accessibility rules (ADR-0208):
  the [relative luminance](https://www.w3.org/TR/WCAG22/#dfn-relative-luminance) and [contrast ratio](https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio) definitions in `gui/contrast.rs`,
  success criteria 1.4.3 (4.5:1, 3:1 for large text), 1.4.11 (3:1 for marks), 1.4.1, 2.1.1 and 2.4.7 for the Shell's palettes.
- [Open Watcom](https://github.com/open-watcom/open-watcom-v2) — its OS/2 headers and import libraries give the ordinal table ([`doc/os2_ordinals.md`](os2_ordinals.md)) and, in `os2/pmstddlg.h`,
  the values of the drop messages the SDK took from it (`DM_RENDERPREPARE` and others, round nine follow-ups), and in `uconv.h`, `netdb.h`, `arpa/inet.h`,
  `sys/socket.h` and `sys/ioctl.h` the prototypes of the rest of UCONV and of TCPIP32's own calls;
  its compiler builds the test programs; its IPF compiler's [`wipfc` sources](https://github.com/open-watcom/open-watcom-v2/tree/master/bld/wipfc/cpp) and output give the INF / HLP layouts (ADR-0132,
  ADR-0146).
- The PM Reference on printers (round seventy-four, ADR-0238):
  [`DevPostDeviceModes`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/060_L2_DevPostDeviceModes.html),
  [`SplEnumQueue`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/1280_L2H_SplEnumQueueSyntax.html),
  [`SplEnumPrinter`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/1264_L2H_SplEnumPrinterSyntax.html),
  [`SplQueryQueue`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/1530_L2H_SplQueryQueueSyntax.html),
  [`SplQmOpen`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/1434_L2H_SplQmOpenSyntax.html) and [`SplQmWrite`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/1455_L2H_SplQmWriteSyntax.html) with the pages after each (levels,
  results, errors), and the structures [`DRIVDATA`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/351_L2_DRIVDATA.html),
  [`HCINFO`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/543_L2_HCINFO.html),
  [`PRQINFO3`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/931_L2_PRQINFO3.html),
  [`PRDINFO3`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/811_L2_PRDINFO3.html) and [`PRINTERINFO`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/844_L2_PRINTERINFO.html).
- The PM Reference's frame control messages (round nine P2):
  [`WM_COMMAND`'s default processing](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1596_L3H_WM_COMMANDDefaultPro.html) ("sending it the client window if it exists,
  otherwise the message is thrown away"), [`WM_CLOSE`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1588_L3_WM_CLOSEinFrameContr.html),
  and the action bar's [`WM_INITMENU`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1633_L3_WM_INITMENUinFrameCo.html),
  [`WM_MENUSELECT`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1645_L3_WM_MENUSELECTinFrame.html),
  [`WM_DRAWITEM`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1598_L3_WM_DRAWITEMinFrameCo.html) and [`WM_MEASUREITEM`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1639_L3_WM_MEASUREITEMinFram.html) passed to `FID_CLIENT`:
  what a frame not subclassed hands on to its client.
- The Control Program Reference's advanced VIO pages (round eight C9):
  [VioAssociate](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/2292_L2H_VioAssociateRemarks.html),
  [VioCreatePS](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/2313_L2H_VioCreatePSParameter.html),
  [VioDestroyPS](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/2328_L2H_VioDestroyPSRemarks.html),
  [VioGetDeviceCellSize](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/2394_L2H_VioGetDeviceCellSize.html),
  [VioSetDeviceCellSize](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/2620_L2H_VioSetDeviceCellSize.html),
  [VioShowPS](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/2663_L2H_VioShowPSParameters.html):
  parameters, limits (255 rows and columns), return codes and remarks; Open Watcom's `pmavio.h` and `os2386.lib` for the prototypes and VIOCALLS ordinals.
- Fonts of the VIO ROM font sizes (round eight C8, ADR-0012 addendum 2026-12-16):
  [unscii](https://github.com/viznut/unscii/tree/257b4dfeb50651510fe8b9cf4f151a148a4490e4) (`fontfiles/unscii-8.hex`, public domain) and [Terminus Font 4.49.1](https://downloads.sourceforge.net/project/terminus-font/terminus-font-4.49/terminus-font-4.49.1.tar.gz) (`ter-u14n.bdf`, SIL OFL 1.1) — the glyphs themselves, embedded.
- IBM's OS/2 Warp 4.5 Toolkit books (the PM and Control Program References,
  the TCP/IP Programming Reference) as HTML in [komh/komh.github.io](https://github.com/komh/komh.github.io/tree/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books) — e.g.
  [`DRAGIMAGE`'s `fl`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/318_L2H_DRAGIMAGEFieldfl.html) for the polygon and outline drag images,
  [`WinQuerySysValue`'s keyboard values](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/2299_L2H_WinQuerySysValuePara.html) ["Handling Signal Exceptions"](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp2/814_L4_HandlingSignalExcept.html) for the screen group's signal focus,
  the [button styles](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/005_L3_ButtonControlStyles.html) and [`BTNCDATA`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/134_L2_BTNCDATA.html) for picture push buttons,
  the PM Programming Guide's chapters on [containers](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1277_L1_ContainerControls.html),
  [notebooks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm5/000_L1_NotebookControls.html),
  [sliders](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm5/345_L1_SliderControls.html) and [value sets](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm5/394_L1_ValueSetControls.html),
  the container's lazy drag notifications [`CN_PICKUP`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/569_L3H_CN_PICKUPSyntax.html),
  [`CN_DROPNOTIFY`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/472_L3H_CN_DROPNOTIFYSyntax.html) and [`CNRLAZYDRAGINFO`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/207_L2_CNRLAZYDRAGINFO.html),
  the lazy drag's [`DrgLazyDrag`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/268_L2H_DrgLazyDragRemarks.html),
  [`DrgLazyDrop`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/273_L2H_DrgLazyDropSyntax.html),
  [`DrgCancelLazyDrag`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/174_L2H_DrgCancelLazyDragRem.html),
  [`WM_PICKUP`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/972_L3H_WM_PICKUPRemarks.html) and [`DM_DROPNOTIFY`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1192_L3H_DM_DROPNOTIFYRemarks.html),
  and [`WM_BEGINDRAG`'s `fPointer`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/4073_L3H_WM_BEGINDRAGFieldfPo.html) for the begin-drag key,
  the font dialog's [`WM_DRAWITEM`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1058_L3H_WM_DRAWITEMinFontDia.html) and [`FONTDLG.fl`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/438_L2H_FONTDLGFieldfl.html) for its owner-drawn preview,
  [`DM_DROPHELP`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1183_L3H_DM_DROPHELPRemarks.html) and [`CN_DROPHELP`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/483_L3H_CN_DROPHELPRemarks.html) for drop help,
  the MLE's [`WM_CONTROL` notifications](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/2685_L3H_WM_CONTROLinMultilin.html) and [`MLEOVERFLOW`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/724_L2_MLEOVERFLOW.html) for its overflow notifications,
  [`DosWaitChild`'s return values](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp1/1947_L2H_DosWaitChildReturnVa.html) and the 1.x [`DosCwait`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/prcp/021_L2_DosCwait.html) for its error code 13,
  the [value set's `WM_DRAWITEM`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/3907_L3H_WM_DRAWITEMinValueSe.html) for its owner-drawn parts,
  [`WinLoadFileIcon`'s remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/1394_L2H_WinLoadFileIconRemar.html) and [`fPrivate`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/1391_L2H_WinLoadFileIconParam.html) for the order a file's icon is looked for in (ADR-0170 addendum 2026-12-13),
  and [`WinDrawPointer`'s `ulHalftone`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/738_L2H_WinDrawPointerParame.html) for `DP_MINIICON`, "Bit map of a mini icon" (its value,
  0x0004 as `DP_MINI`,
  from the Toolkit 4.5 `pmwin.h` in [bitwiseworks/os2tk45](https://github.com/bitwiseworks/os2tk45) and osFree's [`winpointers.uni`](https://github.com/osfree-project/osfree/blob/master/tools/UNI2/UNI/os2/pm/win/winpointers.uni);
  ADR-0159 addendum 2026-12-13).
- IBM's OS/2 2.0 Toolkit headers as kept by [OS2World/DEV-SAMPLES-IBM_OS2_2-0_Toolkit](https://github.com/OS2World/DEV-SAMPLES-IBM_OS2_2-0_Toolkit) — [`SOM.H`](https://github.com/OS2World/DEV-SAMPLES-IBM_OS2_2-0_Toolkit/blob/eefd859f3f9a73c27387641ffb1e47c3dbd3970f/C/OS2H/SOM.H) and `SOMTYPES.H` give `somConstructClass`'s arguments and purpose (ADR-0070 addendum),
  [`SOMCDEV.H`](https://github.com/OS2World/DEV-SAMPLES-IBM_OS2_2-0_Toolkit/blob/eefd859f3f9a73c27387641ffb1e47c3dbd3970f/C/OS2H/SOMCDEV.H) `somCheckArgs`'s prototype;
  the SDK declares both after them (round eight W6, `somClassDataStructure` and `somTD_classInitRoutine` too); no header gives `somSaveMetrics` / `somWriteMetrics` one;
  only the headers are read.
- [osFree](https://github.com/osfree-project/osfree) (BSD-3-Clause) — its `SOM/som/makefile` exports give `SOM.DLL`'s ordinals 1–47 ([ADR-0070](adr/0070-som-ordinals-from-osfree.md)),
  its [PMMERGE makefile](https://github.com/osfree-project/osfree/blob/a2ac02f91d5549a44ac4119a50a3df9ab47a6552/OS2/PM/Client/PMMERGE/makefile) the ordinals of `WinQueryControlColors` and `WinSetControlColors`, which 2ine's [`os2imports.pl`](https://github.com/icculus/2ine/blob/1ca194f39b6322d5c6cc1006616ed6a62f74c193/os2imports.pl) (zlib) gives too; nothing else of it is used.
- IBM's rxSock documentation, `RXSOCK.DOC` (1.0, in the [archive EDM/2 links](https://www.edm2.com/index.php/RxSock)) — REXX sockets (ADR-0153); only the documentation is read.
- IBM's [*OS/2 Procedures Language 2/REXX* reference](https://www.os2.kr/komh/os2books/rexx/index.html) (os2.kr) — REXXUTIL's screen, keyboard, EA, INI and Workplace Shell functions (ADR-0084 addenda),
  and [SysSaveObject](https://www.os2.kr/komh/os2books/rexx/063_L2_SysSaveObject.html), [SysSetIcon](https://www.os2.kr/komh/os2books/rexx/065_L2_SysSetIcon.html),
  [SysWaitNamedPipe](https://www.os2.kr/komh/os2books/rexx/071_L2_SysWaitNamedPipe.html) and [SysGetMessage](https://www.os2.kr/komh/os2books/rexx/054_L2_SysGetMessage.html) (round seven K7).
  `WinSaveObject` / `WinSetFileIcon`'s ordinals (PMWP.285 / .210) and `ICONINFO`'s layout and `ICON_*` values are Open Watcom's (`pmwp.h`, `os2def.h`).
- emx's and bitwiseworks LIBCn's Far16 thunk [`thunk1.s`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/lib/sys/386/thunk1.s) — how 32-bit code calls 16-bit APIs through `DosFlatToSel` (ADR-0134 addendum).
- LLVM's [libc++ 19.1.7](https://github.com/llvm/llvm-project/releases/tag/llvmorg-19.1.7) (Apache-2.0 WITH LLVM-exception) — the SDK's C++ standard library with clang, pinned by SHA-256 (`vendor/setup_libcxx.sh`, ADR-0103 addendum):
  its headers and four compiled sources (`src/string.cpp`, `src/algorithm.cpp`, `src/functional.cpp`, `src/hash.cpp`), its `include/__config_site.in`, `vendor/llvm/default_assertion_handler.in`, `include/__mbstate_t.h` and `include/__configuration/platform.h` read for Warpine's own `sdk/libcxx/config`;
  ISO C99 (the [N1256 draft](https://www.open-std.org/jtc1/sc22/wg14/www/docs/n1256.pdf)) for the C runtime's `<math.h>`, `<inttypes.h>`, `<wchar.h>`, `strtof` / `strtold`, `lldiv`, `setbuf`, `fgetpos` / `fsetpos` and `perror`.
- bitwiseworks' package repository [rpm.netlabs.org](https://rpm.netlabs.org/release/00/) — LIBCn 0.1.14, LIBCx 0.7.5 and GCC 9.2.0's runtime as pinned regression inputs (`vendor/setup_ported.sh`, ADR-0175 addendum); run, never disassembled.
- bitwiseworks LIBCn's [`dos-data.imp`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/libos2/dos-data.imp) — DOSCALLS 419 `DOS32TIB` as an absolute symbol (with Open Watcom's `bseord.h`:
  `ORD_DOS32TIB`).
- bitwiseworks LIBCn's [`os2emx.h`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/include/os2emx.h) and [`b_panic.c`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/lib/sys/b_panic.c) — `DosSysCtl`'s prototype, its function 2 and the one use made of it (ADR-0218).
- VICE 2.4's OS/2 [status window](https://github.com/lubomyr/vice-2.4/blob/8c4b6643596cd8c718481c6c698c2051682df7b4/src/arch/os2/unused/ui_status.c) (GPL-2.0-or-later) — a program that defines `DB_RAISED` as 0x400 itself and draws with it (ADR-0218); nothing copied.
- ISO 32000-1, *Document management — Portable document format — Part 1:
  PDF 1.7*,
  as [Adobe's public copy](https://opensource.adobe.com/dc-acrobat-sdk-docs/pdfstandards/PDF32000_2008.pdf) — the file structure (header, objects, cross-reference table, trailer), page objects, content streams, paths, text, Type 3 fonts, `ToUnicode` maps and image XObjects the PDF printer writes, kept to what PDF 1.4 has;
  [RFC 1950](https://www.rfc-editor.org/rfc/rfc1950) — the zlib data of `FlateDecode` streams ([ADR-0202](adr/0202-pdf-printer.md), [ADR-0239](adr/0239-text-and-lines-in-the-pdf.md)).
- Knut St.
  Osmundsen's kStuff,
  [`kLdrModLX.c`](https://github.com/VirtualMonitor/VirtualMonitor/blob/71d1bf9b1e7b392a7bd0c73dc217138dc5865651/src/libs/kStuff/kStuff/kLdr/kLdrModLX.c) (MIT), and icculus's 2ine,
  [`lx_loader.c`](https://github.com/icculus/2ine/blob/1ca194f39b6322d5c6cc1006616ed6a62f74c193/lx_loader.c) (zlib) — the records of packed LX pages (EXEPACK) and NE's iterated segments ([ADR-0176](adr/0176-exepack-pages.md));
  Open Watcom's [`exeos2.h`](https://github.com/open-watcom/open-watcom-v2/blob/66f2a394f009f609b1ee29c62d268946ec8a5ce5/bld/watcom/h/exeos2.h) — `SEG_ITERATED` (NE's part removed,
  ADR-0220).
- bitwiseworks libc's import lists [`socket_tcpipv4.imp`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/libsocket/socket_tcpipv4.imp) and [`socket.imp`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/libsocket/socket.imp) — the SO32DLL and TCP32DLL ordinals of TCP/IP 4.0 (ADR-0173;
  LGPL-2.1 and Berkeley BSD, both compatible, ADR-0175), and its [`<sys/socket.h>`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/include/sys/socket.h) — TCP/IP 4.0's `msghdr`, checked against Open Watcom's `tcpip32.lib`;
  only the lists are read.
  bitwiseworks LIBCn's [`libos2/dos.imp`](https://github.com/bitwiseworks/libc/blob/a505565664ac43843f6cb5363755675f2f9c16c1/src/emx/src/libos2/dos.imp) — `DosQueryMemState`'s ordinal (ADR-0175).
  The Apache Portable Runtime's [`os2calls.c`](https://apache.googlesource.com/apr/+/1.2.x/network_io/os2/os2calls.c) (Apache-2.0) — SO32DLL's export names (`SOCKET`, `SELECT` …) and its OS/2-form select.
- IBM's *TCP/IP Programming Reference* (Warp 4.5 Toolkit,
  TCP/IP 4.21) pages [`accept_and_recv()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/180_L2_accept_and_recv.html),
  [`send_file()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/199_L2_send_file.html) (`sf_parms`, its updated fields,
  `MSG_CLOSE` in its example) and [`os2_ioctl()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/189_L2_os2_ioctl.html) (`SIOSTATAT`'s count and records) — TCPIP32's step 3 (ADR-0182 addendum 2026-12-16);
  [`gethostbyname()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/234_L2_gethostbyname.html) (name server first, then `ETC\HOSTS`, `USE_HOSTS_FIRST=1`),
  [`dn_comp()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/225_L2_dn_comp.html),
  [`dn_find()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/227_L2_dn_find.html),
  [`res_mkquery()`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/266_L2_res_mkquery.html) (`RES_DEFNAMES`) and [the `_res` data structure](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/tcppr/084_L2_The_resDataStructure.html) — the resolver (round eight C4);
  `dn_find`'s ordinal 34 from bitwiseworks libc's TCP/IP 4.0 list and Open Watcom's `tcpip32.lib` (134).
  OpenBSD's libc (ISC licence, compatible, ADR-0175):
  [`inet_net_pton.c`](https://github.com/openbsd/src/blob/2c53affbcc0119d6480b86c18f2790523b6a0aad/lib/libc/net/inet_net_pton.c) and [`inet_net_ntop.c`](https://github.com/openbsd/src/blob/515e489c3d599b9cfcdf9cf6842ac49f92e154d6/lib/libc/net/inet_net_ntop.c) — the IPv6 forms of `inet_net_pton` / `inet_net_ntop` (round eight C6);
  Open Watcom's `h/os2/net/if.h`, `netinet/if_ether.h`, `net/route.h` and `sys/ioctlos2.h` — `os2_ioctl`'s `ifmib`, `oarptab` and `rtentries` and their command numbers.
  FreeBSD's copies of BIND's libbind (ISC licence, compatible, ADR-0175):
  [`inet_neta.c`](https://github.com/freebsd/freebsd-src/blob/a260a69ff6cdadde740d883331ab9402e444e854/lib/libc/inet/inet_neta.c),
  [`inet_net_pton.c`](https://github.com/freebsd/freebsd-src/blob/a260a69ff6cdadde740d883331ab9402e444e854/lib/libc/inet/inet_net_pton.c),
  [`inet_net_ntop.c`](https://github.com/freebsd/freebsd-src/blob/a260a69ff6cdadde740d883331ab9402e444e854/lib/libc/inet/inet_net_ntop.c),
  [`nsap_addr.c`](https://github.com/freebsd/freebsd-src/blob/a260a69ff6cdadde740d883331ab9402e444e854/lib/libc/inet/nsap_addr.c) — the forms and widths of `inet_neta`,
  `inet_net_pton` / `inet_net_ntop` and `inet_nsap_addr` / `inet_nsap_ntoa`;
  [`herror.c`](https://github.com/freebsd/freebsd-src/blob/a260a69ff6cdadde740d883331ab9402e444e854/lib/libc/resolv/herror.c) (BSD-3-Clause and ISC) — `herror`'s line and `hstrerror`'s texts;
  [`errlst.c`](https://github.com/freebsd/freebsd-src/blob/a260a69ff6cdadde740d883331ab9402e444e854/lib/libc/gen/errlst.c) (BSD-3-Clause) — `sock_strerror`'s and `psock_errno`'s texts.
  Only behaviour and texts are taken; the code is Warpine's own.
- Microsoft's [*PE Format*](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format) specification and its 64-bit Windows guides ([*The New Data Types*](https://learn.microsoft.com/en-us/windows/win32/winprog64/the-new-data-types),
  [*Interprocess Communication*](https://learn.microsoft.com/en-us/windows/win32/winprog64/interprocess-communication), [*x64 exception handling*](https://learn.microsoft.com/en-us/cpp/build/exception-handling-x64),
  [*x64 calling convention*](https://learn.microsoft.com/en-us/cpp/build/x64-calling-convention)) — how PE and Win32 were carried to 64-bit,
  a precedent for WE's container, types, handles and exceptions (ADR-0109 addendum, ADR-0179, ADR-0180);
  WE is not PE.
- [RFC 3493](https://www.rfc-editor.org/rfc/rfc3493), [RFC 3542](https://www.rfc-editor.org/rfc/rfc3542), [RFC 4291](https://www.rfc-editor.org/rfc/rfc4291), [RFC 5952](https://www.rfc-editor.org/rfc/rfc5952),
  [RFC 3596](https://www.rfc-editor.org/rfc/rfc3596),
  [RFC 4443](https://www.rfc-editor.org/rfc/rfc4443) and POSIX.1-2017's [`getaddrinfo`](https://pubs.opengroup.org/onlinepubs/9699919799/functions/getaddrinfo.html) and [`poll`](https://pubs.opengroup.org/onlinepubs/9699919799/functions/poll.html) — IPv6 for 32-bit programs and TCPIP64,
  WE programs' socket module (ADR-0181).
- [RFC 1035](https://www.rfc-editor.org/rfc/rfc1035) — DNS messages, for the resolver (`res_*`):
  queries, the TC flag and messages over TCP with their two-byte length (§4.2.2); answer records and compression (§4.1.3, §4.1.4), inverse queries (§6.4), reverse names (§3.5).
- [RFC 791](https://www.rfc-editor.org/rfc/rfc791), [RFC 792](https://www.rfc-editor.org/rfc/rfc792) and [RFC 1071](https://www.rfc-editor.org/rfc/rfc1071) — the IPv4 header, ICMP and the Internet checksum, for raw ICMP sockets and `PING.EXE` (ADR-0152).
- The [Universal Declaration of Human Rights](https://www.un.org/en/about-us/universal-declaration-of-human-rights) (United Nations) — the long text that `samples/pm_mle_scroll_test` scrolls through.
- KDE's Breeze icons and cursors with their [SVG cursor format](https://github.com/KDE/breeze/blob/master/cursors/svg-cursor-format.md) (ADR-0147).
- **Locales** (ADR-0233):
  IBM's *Unicode Programming Reference*,
  [`UniCreateLocaleObject`](https://www.os2.kr/komh/os2books/os2tk45/uniapi.htm) (the locale variables and their order); EDM/2, [`SET LANG`](https://www.edm2.com/index.php/LANG);
  IBM VisualAge C++, [Locale Implementation](https://komh.github.io/os2books/dbcs/xprmos2/016_L3_LocaleImplementation.html);
  POSIX.1-2024, [8.2 Internationalization Variables](https://pubs.opengroup.org/onlinepubs/9799919799/basedefs/V1_chap08.html).
- The Unicode [CLDR 49.1](https://github.com/unicode-org/cldr-json/tree/72ac80309c11b63a0a67f64211ac10274fa49bf7) (Unicode License v3) — the formats of dates, money and numbers of each region (`loader/locale_formats.rs`), and the names of days, months, languages and countries (`src/uls/texts.rs`, which carries its notice;
  from the npm packages `cldr-core`, `cldr-dates-full`, `cldr-localenames-full`, `cldr-misc-full` and `cldr-numbers-full` 49.1.0, by `vendor/setup_cldr.sh`).
- **LIBUNI** (ADR-0234, 0235):
  IBM's *Unicode Programming Reference*,
  [the calls, UCONV's too, with their errors, the items and structures](https://www.os2.kr/komh/os2books/os2tk45/uniapi.htm); Open Watcom's `unidef.h`, `ulsitem.h` and `ulserrno.h` (constants) and `libuls.lib` (ordinals);
  [ICU4X](https://github.com/unicode-org/icu4x) 2.4 (Unicode-3.0;
  the crates `icu_properties`, `icu_casemap`, `icu_normalizer`, `icu_collator`) for what Unicode says about characters, and for the order of texts, with [UAX #15](https://www.unicode.org/reports/tr15/) for runs of marks;
  POSIX.1-2024 for what IBM leaves open, and for `<locale.h>`:
  [`strftime`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/strftime.html), [`strptime`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/strptime.html),
  [`strfmon`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/strfmon.html), [`localeconv`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/localeconv.html),
  [`setlocale`](https://pubs.opengroup.org/onlinepubs/9799919799/functions/setlocale.html).
- **Programs in the user's languages** (ADR-0236):
  GNU gettext's manual, [The LANGUAGE variable](https://www.gnu.org/software/gettext/manual/html_node/The-LANGUAGE-variable.html) (a list of languages in order); [RFC 4647](https://www.rfc-editor.org/rfc/rfc4647), 3.4 *Lookup* (from the exact name to the shorter one).
- **Warpine's own texts translated** (ADR-0237): GNU gettext's manual, [The Format of PO Files](https://www.gnu.org/software/gettext/manual/html_node/PO-Files.html) (`msgid`, `msgstr`, comments, `fuzzy`).
- [ICU's conversion tables](https://github.com/unicode-org/icu-data/tree/main/charset/data/ucm) (Unicode License) — the DBCS lead-byte ranges of code pages 942, 943, 1381 and 1386.
- [RFC 3629](https://www.rfc-editor.org/rfc/rfc3629) (UTF-8) and Unicode's [UAX #11, East Asian Width](https://www.unicode.org/reports/tr11/) — codepage 1208 as an opted-in process codepage, and which characters take two VIO cells (ADR-0184).
- [QWERTZ](https://en.wikipedia.org/wiki/QWERTZ), [AZERTY](https://en.wikipedia.org/wiki/AZERTY), [QWERTY](https://en.wikipedia.org/wiki/QWERTY), [British and American keyboards](https://en.wikipedia.org/wiki/British_and_American_keyboards),
  the [Polish programmers'](https://en.wikipedia.org/wiki/Polish_alphabet#Computers) and [Romanian](https://en.wikipedia.org/wiki/Romanian_alphabet#Romanian_keyboards) keyboards (Wikipedia) — the key assignments of Warpine's keyboard layouts (ADR-0139;
  the Latin-2 ones, round nine C2).
  Unicode's [CP852.TXT](https://www.unicode.org/Public/MAPPINGS/VENDORS/MICSFT/PC/CP852.TXT) — code page 852's table.
- The 16-bit *Programming Reference*'s [`KbdXlate`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/prcp/545_L2_KbdXlate.html) (translation over several calls for accent keys,
  `xlatestate1` / `xlatestate2`) and the *Control Program Reference*'s [`KBD_SETTRANSTABLE` remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/cp2/1315_L3H_KBD_SETTRANSTABLE50h.html) (an accent key's next key,
  Space, the not-an-accent case;
  the layout and subcountry IDs) — the dead keys of ADR-0139's 2026-12-16 addendum.
- The *PM Reference*'s [`WinSetWindowUShort` indices](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/3227_L2H_WinSetWindowUShortPa.html) (`QWS_FLAGS` and its `FF_*` indicators;
  the values from Open Watcom's `<pmwin.h>`),
  [`WM_FORMATFRAME` in frame controls](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/1630_L3H_WM_FORMATFRAMEinFram.html) (a subclass calls the previous procedure and adds its controls' `SWP`s after the client's),
  [`WinSetActiveWindow`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/2734_L2H_WinSetActiveWindowRe.html) and [`WinSetMultWindowPos`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/2974_L2H_WinSetMultWindowPosR.html) — round seven P2's frame states.
- Flatpak's [sandbox permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html): a model for Warpine's application permissions (`doc/TODOs.md`, Security), its categories (files with `:ro` / `:create` and the `xdg-*` folders,
  network, devices with USB queries, the session bus's default of owning the app's own name and talking to portals, conditional grants and denials), the default sandbox and the advice to prefer portals to broad grants.
  A design reference only; no code or text is taken from it (ADR-0211).
- The *PM Reference* on metafiles (ADR-0212):
  [`DevCloseDC`'s return value](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm1/022_L2H_DevCloseDCReturnValu.html) (a metafile device context's handle),
  the [metafile restrictions](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm5/499_L3_MetafileRestrictions.html) and the [metafile data format](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm5/500_L3_MetafileDataFormat.html) (read to decide against writing it in a first step;
  nothing is taken from it).
- The *PM Reference*'s window parameters (ADR-0209):
  [`WinSetWindowText` remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/3197_L2H_WinSetWindowTextRema.html) ("sends a WM_SETWINDOWPARAMS message to the window"),
  [`WM_SETWINDOWPARAMS`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/4870_L3H_WM_SETWINDOWPARAMSPa.html) and [its default processing](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/4873_L3H_WM_SETWINDOWPARAMSDe.html) ("takes no action … other than to set rc to FALSE"),
  [`WM_QUERYWINDOWPARAMS`' `pwndparams`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/4757_L3H_WM_QUERYWINDOWPARAMS.html) ("the flags in fsStatus are cleared as each item is processed") and [its default processing](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm3/4763_L3H_WM_QUERYWINDOWPARAMS.html) (the sizes set to 0,
  FALSE);
  the values and `WNDPARAMS` from Open Watcom's `<pmwin.h>`.
- The *PM Reference*'s [`WinDismissDlg` remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/668_L2H_WinDismissDlgRemarks.html) ("hides the dialog window without destroying it"),
  [`WinProcessDlg` remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/1747_L2H_WinProcessDlgRemarks.html) ("shows the window,
  if it is hidden") and [`WinDlgBox` remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/694_L2H_WinDlgBoxRemarks.html) (`WinLoadDlg` + `WinProcessDlg` + `WinDestroyWindow`) — round eight P3.
- The *PM Reference*'s hook pages [`HK_DESTROYWINDOW`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1551_L4_HK_DESTROYWINDOWDest.html) ("sent after the WM_DESTROY message has been sent and just before the window becomes invalid"),
  [`HK_CODEPAGECHANGED`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1550_L4_HK_CODEPAGECHANGECod.html) (called "after setting the new code page", always the next in the chain),
  [`HK_FINDWORD`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1552_L4_HK_FINDWORDFindWordH.html) (from `WinDrawText` with `DT_WORDBREAK`;
  TRUE draws up to the word), and [`HK_LOADER`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1558_L4_HK_LOADERLoaderHook.html) and [`HK_REGISTERUSERMSG`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1565_L4_HK_REGISTERUSERMSGRe.html) (read;
  too unclear to call:
  no `LHK_*` values, `arRMP`'s type unsettled) — round eight P2;
  [`HK_CHECKMSGFILTER`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1549_L4_HK_CHECKMSGFILTERChe.html),
  [`HK_MSGINPUT`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1562_L4_HK_MSGINPUTMessageIn.html) and [`HK_WINDOWDC`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1567_L4_HK_WINDOWDCDeviceCon.html),
  with the order of a [hook chain](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1547_L3_HookChains.html) — round fifty-one.
- The *PM Reference*'s [`WinSetMsgInterest`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/2944_L2H_WinSetMsgInterestSyn.html) and [`WinSetClassMsgInterest`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/2752_L2H_WinSetClassMsgIntere.html) (no effect without the message-control hook;
  `SMI_*`, `SMIM_ALL` leaving `WM_QUIT`),
  the [`MsgControlHook`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1560_L4_HK_MSGCONTROLMessage.html) and [`JournalPlaybackHook`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm4/1556_L4_HK_JOURNALPLAYBACKJo.html) pages (`fSkip`,
  the current message, the delay returned, input disabled), and [`WinSetHook`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/pm2/2894_L2H_WinSetHookSyntax.html);
  `MCHK_*` and `SMI_*` values from Open Watcom's `<pmwin.h>` — round seven P3.
- [Keyboard Scan Codes](https://www.stanislavs.org/helppc/scan_codes.html) (HelpPC) — the extended keys' scan codes.
- [ArcaOS kernel errata](https://www.arcanoae.com/wiki/arcaos/kernel-errata/) (Arca Noae) — `THREADS=`'s range.
- PKWARE's [ZIP file format specification](https://pkware.cachefly.net/webdocs/casestudies/APPNOTE.TXT) (APPNOTE.TXT) and [TOML 1.0](https://toml.io/en/v1.0.0) — the `.WAP` package's ZIP subset and its manifest, `WAP.TOML` (ADR-0165);
  [RFC 8032](https://www.rfc-editor.org/rfc/rfc8032) (Ed25519) and [FIPS 180-4](https://csrc.nist.gov/pubs/fips/180-4/upd1/final) (SHA-256) — its signatures, `WAP.SIG`, through the `ed25519-dalek` and `sha2` crates.
- freedesktop.org's [Desktop Notifications Specification](https://specifications.freedesktop.org/notification-spec/latest/) and [D-Bus Specification](https://dbus.freedesktop.org/doc/dbus-specification.html) — notifications on the host's desktop through Warpine's own D-Bus client (ADR-0171).
- xdg-desktop-portal's [Settings interface](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html) — `ReadOne`, `Read` and the `reduced-motion` key;
  the GTK backend's [`settings.c`](https://raw.githubusercontent.com/flatpak/xdg-desktop-portal-gtk/main/src/settings.c) and KDE's [`settings.cpp`](https://invent.kde.org/plasma/xdg-desktop-portal-kde/-/raw/master/src/settings.cpp),
  read for which keys each serves;
  no code is taken from them (ADR-0216).
- IBM's tip file *OSWPDESK - Warp Desktop Problems and Recovering User INI Files* (1995), as [`WPDESK.FAX`](https://discmaster.textfiles.com/view/21568/36-Tips.zip/WPDESK.FAX) — the Desktop Settings notebook's Archive page,
  which turns the Archive function on and holds "Display Recovery Choices At Every System Restart", and the key files and Desktop kept for "the last three starts", listed on a recovery screen (round eight S7);
  the other checkbox's wording, the wait, the archives' layout and the recovery window are Warpine's own.
- The *Presentation Manager Programming Reference*'s `GpiQueryFonts` pages ([`plReqFonts`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/gpi2/1598_L2H_GpiQueryFontsParamet.html),
  [`afmMetrics`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/gpi2/1600_L2H_GpiQueryFontsParamet.html),
  [the return value](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/gpi2/1601_L2H_GpiQueryFontsReturnV.html),
  [`flOptions`](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/gpi2/1596_L2H_GpiQueryFontsParamet.html),
  [remarks](https://github.com/komh/komh.github.io/blob/f80362d5ad2067477171e9f03df9c30a4f90e997/os2books/os2tk45/gpi2/1603_L2H_GpiQueryFontsRemarks.html)) — the counts in and out, the options, `lMatch` (ADR-0205);
  the `FM_*` values from Open Watcom's `os2def.h` and `FWEIGHT_*` from its `pmgpi.h`.
- Microsoft's OpenType specification:
  [the font file](https://learn.microsoft.com/en-us/typography/opentype/spec/otff) (table directory, collections), [`name`](https://learn.microsoft.com/en-us/typography/opentype/spec/name),
  [`OS/2`](https://learn.microsoft.com/en-us/typography/opentype/spec/os2) (`usWeightClass` and `fsSelection`'s offsets),
  [`post`](https://learn.microsoft.com/en-us/typography/opentype/spec/post) (`isFixedPitch`) — the fields `src/gui/sfnt_names.rs` reads (ADR-0205);
  fontconfig's default directories from the host's `/etc/fonts/fonts.conf`;
  the `<dir>` and `<include>` elements (their `prefix` and `ignore_missing` attributes, a directory's files that start with a digit and end in `.conf`, in sorted order) from fontconfig's [`fonts-conf(5)`](https://www.freedesktop.org/software/fontconfig/fontconfig-user.html) (round nine D1).
- Microsoft's documentation of the BMP format's Windows headers,
  [`BITMAPV4HEADER`](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-bitmapv4header) and [`BITMAPV5HEADER`](https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-bitmapv5header) — their sizes (108, 124),
  the first 40 bytes laid out as `BITMAPINFOHEADER`'s, the colour masks at 40 and `BI_BITFIELDS` / `BI_JPEG` / `BI_PNG`, so that `bitmap_codec.rs` reads a background `.BMP` with them (round nine S1).
- Input method frameworks of other systems, their structure only (ADR-0215):
  Apple's [InputMethodKit](https://developer.apple.com/documentation/inputmethodkit), Microsoft's [Text Services Framework](https://learn.microsoft.com/en-us/windows/win32/tsf/text-services-framework),
  Android's [`InputMethodService`](https://developer.android.com/reference/android/inputmethodservice/InputMethodService) and [`InputConnection`](https://developer.android.com/reference/android/view/inputmethod/InputConnection).
- The input method calls of OS/2's DBCS editions (ADR-0215 stage 4):
  IBM's [*OS/2 32 bit Input Method*](https://github.com/komh/komh.github.io/tree/d71472fc3990c54d8edd93b5015aa7894cf559c6/os2books/dbcs/im32) specification (release 1.0, 1996; behaviour, messages, structures);
  the Toolkit 4.5's [`os2im.h`](https://github.com/bitwiseworks/os2tk45/blob/c0ec7250eded133e9152416a7ae8906c319f7dd6/h/os2im.h) for the values of its names; the ordinals from Open Watcom's `bseord.h`.
- Input methods by a table (ADR-0228):
  the tables from [OpenVanilla](https://github.com/openvanilla/openvanilla/tree/4a5ccb74df46db6872353456acd6dae8de73651b/DataTables), and the `.cin` format as its [guide](https://github.com/openvanilla/openvanilla/blob/master/CinHowTo.markdown) describes it;
  for how Array behaves, its inventor's [specification](https://github.com/gontera/array30/tree/master/array30_spec) and his [statement on its use](https://github.com/gontera/array30/wiki);
  and the [Array Input Method Public License](https://array.com.tw/company/array_license.pdf), which covers its tables; their home is [gontera/array30](https://github.com/gontera/array30),
  compared 2026-12-25.
- Cangjie's fifth generation (ADR-0228 addendum 2026-12-27):
  the table [`linuxcjbig5.zip`](http://cbflabs.com/upfile/135/linuxcjbig5.zip) on [the page of its inventor's studio](http://cbflabs.com/index.php?id=135); [Wikipedia](https://en.wikipedia.org/wiki/Cangjie_input_method) on the patent; the codes compared with [Jackchows/Cangjie5](https://github.com/Jackchows/Cangjie5) (MIT), nothing taken from it.
- Bopomofo (ADR-0229):
  [libchewing](https://codeberg.org/chewing/libchewing/src/commit/8534735b14a858ff467ff86c2070b045da540bdf) and [libchewing-data](https://codeberg.org/chewing/libchewing-data/src/commit/8875689e4d78387aad6def4d124b65282993eb95) (LGPL-2.1-or-later, one file GPL-3.0-or-later; the language model CC BY 4.0), fetched and patched, not copied.
- Pinyin (ADR-0230):
  the word list of Android's [PinyinIME](https://android.googlesource.com/platform/packages/inputmethods/PinyinIME/+/49aebad1c1cfbbcaa9288ffed5161e79e57c3679) (Apache 2.0, © 2009 The Android Open Source Project), kept in another form in `apps/pinyin/words`; none of its code.
- Japanese (ADR-0241):
  the conversion and the data of [Mozc](https://github.com/google/mozc/tree/83e3c2bc7dd937cdfaeefc12dffce68a1e4a58bb) (BSD-3-Clause, © Google Inc.; its words largely IPAdic's, © Nara Institute of Science and Technology), fetched and packed, not copied; the conversion written again in Rust after its `converter/`.
  Read for the trial and not taken:
  [Abseil](https://github.com/abseil/abseil-cpp), [Protocol Buffers](https://github.com/protocolbuffers/protobuf), [anthy-unicode](https://github.com/fujiwarat/anthy-unicode).
- Graphics APIs (ADR-0217):
  Khronos' [Vulkan specification](https://registry.khronos.org/vulkan/specs/latest/html/vkspec.html) and [loader interface](https://github.com/KhronosGroup/Vulkan-Loader/blob/main/docs/LoaderInterfaceArchitecture.md), the [OpenGL 1.5 specification](https://registry.khronos.org/OpenGL/specs/gl/glspec15.pdf);
  [Vulkan-Headers v1.3.281](https://github.com/KhronosGroup/Vulkan-Headers/tree/v1.3.281), whose registry (`vk.xml`, Apache-2.0 or MIT) the tables of `src/gpu/` are generated from and whose headers programs are built with (`vendor/setup_vulkan_headers.sh`, by commit);
  Khronos' [Vulkan Conformance Tests](https://github.com/KhronosGroup/VK-GL-CTS/tree/bd3cef040530c66b56a7ad0dbb4d853e44588d5b/external/vulkancts) `vulkan-cts-1.4.7.2` (Apache-2.0), 54 cases of which are written again in `samples/we_vulkan_cts`;
  the crate [ash](https://github.com/ash-rs/ash) 0.38 for the types.
  For OpenGL:
  the [OpenGL 1.1](https://registry.khronos.org/OpenGL/specs/gl/glspec11.pdf) and [GLU 1.3](https://registry.khronos.org/OpenGL/specs/gl/glu1.3.pdf) specifications;
  the registry [`gl.xml`](https://github.com/KhronosGroup/OpenGL-Registry/tree/6af574a14089ccfee87efe230ebcdd8742859813) (Apache-2.0), which `src/gpu/gl/` and `sdk/include/GL/gl.h` are generated from;
  IBM's *OpenGL on OS/2 Warp* for PGL, [mirrored in HTML](https://komh.github.io/os2books/os2tk45/oglbase/); Open Watcom's `GL/pgl.h`, `GL/glu.h` and `opengl.def` for structures, constants and ordinals.
  For OpenGL ES:
  the [EGL 1.5](https://registry.khronos.org/EGL/specs/eglspec.1.5.pdf),
  [OpenGL ES 2.0](https://registry.khronos.org/OpenGL/specs/es/2.0/es_full_spec_2.0.pdf) and [OpenGL ES 3.2](https://registry.khronos.org/OpenGL/specs/es/3.2/es_spec_3.2.pdf) specifications, the same `gl.xml`,
  and [`egl.xml`](https://github.com/KhronosGroup/EGL-Registry/tree/aa39a34729e6d20b0b982e279c351976a5c91075) (Apache-2.0), which `src/gpu/gles/` and the headers in `sdk/include/GLES2`, `GLES3` and `EGL` are generated from.
  The teapot of `samples/we_teapot`:
  [freeglut's `src/fg_teapot_data.h`](https://github.com/freeglut/freeglut/tree/9306405d405e77b978e067a46b193ce524b1d6fe) (X11 licence).
  As designs only, Mesa's [Venus](https://docs.mesa3d.org/drivers/venus.html) and [virglrenderer](https://gitlab.freedesktop.org/virgl/virglrenderer).
- Package signatures (ADR-0226):
  [RFC 9580](https://www.rfc-editor.org/rfc/rfc9580.html) (OpenPGP); GnuPG's [`gpg(1)`](https://www.gnupg.org/documentation/manuals/gnupg/Invoking-GPG.html) and its `doc/DETAILS` (the `--with-colons` records);
  as a design to learn from, Debian's [`apt-secure(8)`](https://manpages.debian.org/unstable/apt/apt-secure.8.en.html) and [`sources.list(5)`](https://manpages.debian.org/unstable/apt/sources.list.5.en.html).
- Servo and thread-local storage (ADR-0248), as designs only: the ADR lists Servo's and `mozjs`'s source files and policies;
  the [System V psABI for AMD64](https://gitlab.com/x86-psABIs/x86-64-ABI), Ulrich Drepper's [ELF Handling For Thread-Local Storage](https://www.akkadia.org/drepper/tls.pdf) and [Rust's target tier policy](https://doc.rust-lang.org/rustc/target-tier-policy.html).
- **How the C library fails** (ADR-0248):
  C99 (ISO/IEC 9899:1999, [WG14 N1256](https://www.open-std.org/jtc1/sc22/wg14/www/docs/n1256.pdf)) and C11 ([N1570](https://www.open-std.org/jtc1/sc22/wg14/www/docs/n1570.pdf)); where they leave `errno` open,
  the functions' pages of [POSIX.1-2024](https://pubs.opengroup.org/onlinepubs/9799919799/).
