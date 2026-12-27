.* SPDX-License-Identifier: CC-BY-SA-4.0
.* Text Editor's help library (ADR-0150): our own text, compiled by Open
.* Watcom's wipfc into textedit.hlp, which is installed beside TEXTEDIT.EXE.
.* The panel numbers are textedit.h's PANEL_*.
.* Rebuild: make -C apps/textedit help
:userdoc.
:title.Text Editor Help
:h1 res=1 name=GENERAL.Text Editor
:i1 id=editor.Text Editor
:p.Text Editor is Warpine's plain text editor. It opens a text file, lets
you change it and saves it again, keeping the file's line ends as they
were.
:p.The window's title shows the file's name. An asterisk before the name
means the text has changed since it was last saved.
:p.To learn more, choose a topic:
:ul compact.
:li.:link reftype=hd res=10.Opening and saving files:elink.
:li.:link reftype=hd res=11.Editing text:elink.
:li.:link reftype=hd res=12.Finding and replacing text:elink.
:li.:link reftype=hd res=13.Word wrap, fonts and encodings:elink.
:li.:link reftype=hd res=2.Keys:elink.
:eul.
:h1 res=2 name=KEYS.Keys
:i1.keys
:p.These keys work in Text Editor:
:dl compact tsize=18.
:dt.Ctrl+N
:dd.Start a new, empty text.
:dt.Ctrl+O
:dd.Open a file.
:dt.Ctrl+S
:dd.Save the text.
:dt.Ctrl+Z
:dd.Undo the last change.
:dt.Ctrl+Y
:dd.Redo the change Undo took back.
:dt.Shift+Del
:dd.Cut the selected text to the clipboard.
:dt.Ctrl+Ins
:dd.Copy the selected text to the clipboard.
:dt.Shift+Ins
:dd.Paste the clipboard's text.
:dt.Ctrl+A
:dd.Select all of the text.
:dt.Ctrl+F
:dd.Find text.
:dt.F3
:dd.Find the same text again.
:dt.Ctrl+H
:dd.Replace text.
:dt.Ctrl+Home
:dd.Go to the start of the text.
:dt.Ctrl+End
:dd.Go to the end of the text.
:dt.F1
:dd.Show this help.
:edl.
:h1 res=10 name=FILES.Opening and saving files
:i1.files
:p.Choose :hp2.Open:ehp2. from the :hp2.File:ehp2. menu to pick a file
on one of your drives. Choose :hp2.Save:ehp2. to write the text back to
it, or :hp2.Save as:ehp2. to write it to another file.
:p.Before Text Editor starts a new text, opens another file or closes,
it asks whether to save changes you have not saved.
:p.You can also name a file when you start the editor; it opens at once.
:p.The :hp2.File:ehp2. menu lists the last four files you opened or
saved; choose one to open it again.
:p.Choose :hp2.Print:ehp2. to print the text on Warpine's PDF printer:
it becomes a PDF file in the :hp2.SPOOL:ehp2. folder of drive C, named
after the file and the job's number. :hp2.Job properties:ehp2. asks for
the paper and which way it lies; the choice holds until you close Text
Editor.
:h1 res=11 name=EDITING.Editing text
:i1.editing
:p.Type to add text where the cursor is. Select text with the mouse, or
hold Shift while you move the cursor, and type to replace it.
:p.The :hp2.Edit:ehp2. menu cuts, copies, pastes and deletes the
selected text. :hp2.Undo:ehp2. takes back the last change, and
:hp2.Redo:ehp2. puts it back again. Text Editor keeps the last 100
changes: undo them one by one, and redo them as long as you have not
changed the text since.
:p.The toolbar below the menu bar has buttons for the commands used most:
:hp2.New:ehp2., :hp2.Open:ehp2. and :hp2.Save:ehp2.; :hp2.Undo:ehp2. and
:hp2.Redo:ehp2.; :hp2.Cut:ehp2., :hp2.Copy:ehp2. and :hp2.Paste:ehp2.;
:hp2.Find:ehp2. and :hp2.Replace:ehp2.. A button that cannot be used at the moment is
greyed. Clicking a button leaves the cursor in the text.
:p.Scroll through a long text with the scroll bars or the mouse wheel;
the cursor stays where it was until you click or type.
:h1 res=12 name=FINDING.Finding and replacing text
:i1.finding text
:p.Choose :hp2.Find:ehp2. from the :hp2.Edit:ehp2. menu, type the text
to look for and select :hp2.Find:ehp2.. Text Editor selects the next
place it appears after the cursor. Check :hp2.Match case:ehp2. to find
only text with the same capitals.
:p.:hp2.Find next:ehp2. (F3) looks for the same text again.
:p.:hp2.Replace:ehp2. (Ctrl+H) opens a window that stays open while you
work. Type the text to look for and the text to put in its place:
:ul compact.
:li.:hp2.Find next:ehp2. selects the next place the text appears.
:li.:hp2.Replace:ehp2. replaces the selected text and selects the next
place.
:li.:hp2.Replace all:ehp2. replaces it everywhere in the text and tells
how many places were replaced. :hp2.Undo:ehp2. takes all of them back
at once.
:eul.
:p.:hp2.Match case:ehp2. works here as it does for :hp2.Find:ehp2..
:h1 res=13 name=OPTIONS.Word wrap, fonts and encodings
:i1.word wrap
:i1.fonts
:i1.encodings
:p.With :hp2.Word wrap:ehp2. on, long lines are shown on as many rows as
they need, broken between words. The file itself is not changed.
:p.:hp2.Font:ehp2. chooses the font the text is shown in.
:p.:hp2.Show toolbar:ehp2. shows or hides the toolbar.
:p.:hp2.Encoding:ehp2. chooses how files are read and written:
in the system's code page, as they are, or in UTF-8, IBM-850 or
Windows-1252, converted to and from the system's code page. Characters
the system's code page does not have are replaced. Text Editor
remembers the encoding, the recent files and whether the toolbar is
shown.
:euserdoc.
