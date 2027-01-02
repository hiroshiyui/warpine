.* SPDX-License-Identifier: GPL-3.0-or-later
.* pm_ddf_test.ipf - a help library with places the program fills (:ddf.)
.* and push buttons of its own (:pbutton.). Compiled by `make help`.
.* Open Watcom's wipfc leaves out a :ddf. whose number is no panel's, so the
.* places have the numbers of the two other panels.
:userdoc.
:title.Live help
:docprof toc=123 ctrlarea=both.
:ctrldef.
:pbutton id=more res=300 text='~More'.
:ctrl ctrlid=main controls='ESC SEARCH PRINT BACK FORWARD MORE' coverpage.
:ectrldef.
:h1 res=100 id=live.Live
:p.The program fills the two places below.
:ddf res=101.
:p.Between them.
:ddf res=102.
:h1 res=101 id=plain.Plain
:p.This panel is all the help file's.
:h1 res=102 id=other.Other
:p.Another panel.
:euserdoc.
