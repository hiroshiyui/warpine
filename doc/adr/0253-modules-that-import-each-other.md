# 0253. Modules that import each other

- **Status:** Accepted
- **Date:** 2027-01-02
- **Relates to:** ADR-0059 and ADR-0063 (`_DLL_InitTerm`), ADR-0219 (loading modules from any thread), ADR-0245 (missing imports), ADR-0247 (modules by path)
- **Sources:** *Control Program Programming Guide*,
  [DLL Initialization and Termination](https://www.os2.kr/komh/os2books/os2tk45/cp2/789_L2_DLLInitializationand.html) and
  [Creating an Initialization/Termination Function](https://www.os2.kr/komh/os2books/os2tk45/cp2/798_L3_CreatinganInitializa.html);
  *Control Program Programming Reference*, `DosLoadModule` and `DosFreeModule`.

## Context

`A.DLL` may import from `B.DLL`, and `B.DLL` from `A.DLL`. OS/2 links such a pair, and real programs have them: a large library split in two late in its life.
Warpine does not: it loads, links and registers one module at a time, each after those it imports.
In a pair the second one is linked while the first is not registered yet, so what it imports from the first counts as missing (ADR-0245).
A WE program is then refused. A 32-bit one starts, and ends at the first such call.

Mending the loader alone would leave three questions. The public references do not answer any of them:

- **Which of the pair is initialized first?** The guide says only that the initialization routines of a DLL and of the DLLs it loads run on the thread that called `DosLoadModule`, before it returns.
- **What happens when one of them fails?**
- **When does a pair go?** A module goes with its last use (ADR-0219), and one loaded module that imports it is a use. The two of a pair keep each other for ever.

## Decision

1. **A load has three steps: map, link, initialize.**
   - **Map:** the module and every module it imports, at any depth, that is not loaded yet: its file is read, its objects get their memory, and what it exports is known. Each is mapped once, so a circle ends by itself.
   - **Link:** each mapped module's imports are looked up, its fixups applied, its pages protected.
   - **Initialize:** as now, by a chain of `_DLL_InitTerm(hmod, 0)` calls on the loading thread.
2. **Nobody sees half a load.** The mapped modules belong to the load alone until all are linked; then all are registered at once.
   A load that fails before that gives back their memory, and nothing of it was ever to be found.
3. **The order of initialization:** a module after those it imports, as now. In a circle there is no such order, so the one that the load reaches **first** is initialized **last**:
   a program that loads `A.DLL` of the pair gets `B` initialized, then `A`, since `A` was what it asked for. With several imports, they go in the order the file lists them.
   So while `B`'s routine runs, `A`'s has not run. `B` may take addresses in `A`, and call what in `A` needs no initialization.
4. **When one fails,** the load fails with `ERROR_INIT_ROUTINE_FAILED`, and every module of the circle with it: none of them can be used without the others.
   Those already initialized are terminated, as ADR-0219 has it.
5. **A module goes when nothing outside reaches it.** Uses by the program (its loads, its own imports) keep a module, and so does every module they keep.
   A module that only modules of its own circle still import goes, and the circle with it.
6. **The order of termination is the reverse of the order of initialization,** for every free and every failed load.
   It gives a pair an order, and a module that imports another still goes before it.
7. **`Why::Circle` goes,** with its texts: an import from a module of the circle is there, or is missing like any other. (What is left of `Why` is now called `Lack`.)

The factor followed is [*Disposability*](https://12factor.net/disposability): a module starts whole or not at all, and goes whole.

## Alternatives considered

- **Register a module when it is mapped, mark it "not linked yet":** less to change, but each look-up by name or handle from another thread would have to ask for the mark, and one that forgets gives out a module whose calls lead nowhere.
- **Link the second module's imports from the first later, when the first is ready** (a list of fixups left to do): the load has the same three steps, hidden in exceptions to the present order.
- **Initialize in the order of reaching, `A` before `B`:** then a module would be initialized before those it imports in a circle, and after them elsewhere.
  The chosen order keeps the one rule as far as it goes, and is what Windows and ELF loaders do.
- **Keep a circle loaded until the process ends:** simple, but a plug-in of two DLLs would stay with each load and free.

## Consequences

- A pair runs, as 32-bit and as WE.
- Loading `A` or `B` first changes which is initialized first. A pair whose routines need each other works in one order at most, here as anywhere.
- All files of a load are read before the first is linked, so their tables are in the host's memory together. A DLL that is not found is told of a little later than before, still before any code runs.
- A freed module's imports that were terminated in the order of its file (`A` then `B`) are now terminated in the reverse one.
- A program and a DLL that import each other stay as they were: a DLL cannot import from the program.
- Warpine's own choices (3 to 6) go into `doc/unverified.md`.
- What `B` may call in `A` before `A` is initialized (3) is less than it looks: Open Watcom's stack checks need the C library of the DLL they are in.
  A pair that calls each other from its initialization is compiled without them (`-s`), as the sample is.
