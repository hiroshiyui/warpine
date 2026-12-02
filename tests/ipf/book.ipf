.* SPDX-License-Identifier: GPL-3.0-or-later
.* Warpine's own IPF test book (ADR-0132), compiled by Open Watcom's wipfc.
:userdoc.
:title.Warpine Test Book
:h1 res=100.Introduction
:p.Hello from Warpine's own IPF source.
:h2 res=101.Details
:p.A second panel, nested under the first.
:h2 res=102 x=left y=top width=50% height=50%.Positioned panel
:p.An extended entry: its origin and size are given.
:h1 hide res=103.Hidden panel
:p.Not in the contents.
:h1 res=104.Formatting
:p.Plain, :hp2.bold:ehp2. and :hp1.italic:ehp1. words.
:lm margin=5.
:p.An indented paragraph.
:lm margin=1.
:xmp.
two  spaces kept
:exmp.
:p.See :link reftype=hd res=101.the details:elink..
:hide key='x'.Secret text:ehide.
:p.Done.
:euserdoc.
