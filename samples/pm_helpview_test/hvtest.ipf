.* SPDX-License-Identifier: GPL-3.0-or-later
.* pm_helpview_test's own help library, bound as a resource and written
.* to C:\HVTEST.HLP: a launch link to the program itself (its OS/2 path),
.* which in its "launched" mode writes C:\HVLAUNCH.TXT; a :font. and a link
.* into another library (Warpine's WPHELP.HLP, by refid).
.* Rebuild: wipfc -q hvtest.ipf -o hvtest.hlp (Open Watcom, vendor/watcom)
:userdoc.
:title.Help Viewer Test
:h1 res=1.Launching
:p.Start :link reftype=launch object='C:\PM_HELPVIEW_TEST.EXE' data='launched'.the child:elink..
:p.:font facename=Courier size=24x12.Large type:font facename=default size=0x0. and
:link reftype=hd refid=WPFOLDER database='WPHELP.HLP'.folders in Warpine's help:elink..
:euserdoc.
