/* SPDX-License-Identifier: GPL-3.0-or-later */
/* unicode.c - the errors of the calls of Universal Language Support
 * (UCONV, LIBUNI) a program may count on. */
#include <string.h>
#include "kernel_errors.h"
#include <unidef.h>

/* No object, no address of this program's. */
#define NOT_ONE ((void *)0x70)
#define ROOM    32

static UniChar units[ROOM];
static char    bytes[ROOM];

static UconvObject conversion(const UniChar *name)
{
    UconvObject object = NULL;
    needs("UniCreateUconvObject", UniCreateUconvObject((UniChar *)name, &object));
    return object;
}

static const UniChar utf8[] = { 'U', 'T', 'F', '-', '8', 0 };
static const UniChar none[] = { 'I', 'B', 'M', '-', '9', '9', '9', 0 };
static const UniChar half[] = { 'A', 0xD800, 'B', 0 };
static const UniChar hello[] = { 'H', 'e', 'l', 'l', 'o', 0 };

static int to_ucs(UconvObject object, const char *text, size_t cb, size_t room)
{
    void *in = (void *)text;
    UniChar *out = units;
    size_t not_same = 0;
    return UniUconvToUcs(object, &in, &cb, &out, &room, &not_same);
}

static int from_ucs(UconvObject object, const UniChar *text, size_t n, size_t room)
{
    UniChar *in = (UniChar *)text;
    void *out = bytes;
    size_t not_same = 0;
    return UniUconvFromUcs(object, &in, &n, &out, &room, &not_same);
}

static void code_page_objects(void)
{
    UconvObject object = conversion(utf8);
    uconv_attribute_t attributes;

    E(UniCreateUconvObject, ULS_INVALID, "no such code page", UniCreateUconvObject((UniChar *)none, &object));
    E(UniCreateUconvObject, ULS_INVALID, "no place for the object", UniCreateUconvObject((UniChar *)utf8, NULL));
    E(UniMapCpToUcsCp, ULS_INVALID, "no such code page", UniMapCpToUcsCp(999, units, ROOM));
    E(UniMapCpToUcsCp, ULS_INVALID, "no buffer", UniMapCpToUcsCp(850, NULL, ROOM));
    E(UniMapCpToUcsCp, ULS_BUFFERFULL, "7 characters for \"IBM-850\" and its NUL", UniMapCpToUcsCp(850, units, 7));

    E(UniQueryUconvObject, ULS_BADOBJECT, "no object", UniQueryUconvObject(NULL, &attributes, sizeof attributes, NULL, NULL, NULL));
    E(UniQueryUconvObject, ULS_INVALID, "4 bytes of attributes", UniQueryUconvObject(object, &attributes, 4, NULL, NULL, NULL));
    needs("UniQueryUconvObject", UniQueryUconvObject(object, &attributes, sizeof attributes, NULL, NULL, NULL));
    E(UniSetUconvObject, ULS_BADOBJECT, "no object", UniSetUconvObject(NULL, &attributes));
    attributes.version = 9;
    E(UniSetUconvObject, ULS_BADATTR, "another version", UniSetUconvObject(object, &attributes));

    needs("UniFreeUconvObject", UniFreeUconvObject(object));
    E(UniFreeUconvObject, ULS_BADOBJECT, "freed already", UniFreeUconvObject(object));
}

static void conversions(void)
{
    UconvObject object = conversion(utf8);

    E(UniUconvToUcs, ULS_BUFFERFULL, "4 characters for 5", to_ucs(object, "Hello", 5, 4));
    E(UniUconvToUcs, ULS_ILLEGALSEQUENCE, "a byte UTF-8 does not have", to_ucs(object, "A\xFF" "B", 3, ROOM));
    E(UniUconvToUcs, ULS_ILLEGALSEQUENCE, "a character cut short", to_ucs(object, "A\xE3\x81", 3, ROOM));
    E(UniUconvToUcs, ULS_INVALID, "a place missing", UniUconvToUcs(object, NULL, NULL, NULL, NULL, NULL));
    E(UniUconvToUcs, ULS_BADOBJECT, "no object", to_ucs(NULL, "Hello", 5, ROOM));

    E(UniUconvFromUcs, ULS_BUFFERFULL, "4 bytes for 5", from_ucs(object, hello, 5, 4));
    E(UniUconvFromUcs, ULS_ILLEGALSEQUENCE, "half of a pair", from_ucs(object, half, 3, ROOM));
    E(UniUconvFromUcs, ULS_INVALID, "a place missing", UniUconvFromUcs(object, NULL, NULL, NULL, NULL, NULL));
    E(UniUconvFromUcs, ULS_INVALID, "no object", from_ucs(NULL, hello, 5, ROOM));

    E(UniStrToUcs, ULS_BUFFERFULL, "5 characters for 5 and the NUL", UniStrToUcs(object, units, "Hello", 5));
    E(UniStrToUcs, ULS_ILLEGALSEQUENCE, "a byte UTF-8 does not have", UniStrToUcs(object, units, "A\xFF" "B", ROOM));
    E(UniStrToUcs, ULS_INVALID, "a character cut short", UniStrToUcs(object, units, "A\xE3\x81", ROOM));
    E(UniStrToUcs, ULS_INVALID, "a size of -1", UniStrToUcs(object, units, "Hello", -1));
    E(UniStrToUcs, ULS_BADOBJECT, "no object", UniStrToUcs(NULL, units, "Hello", ROOM));

    E(UniStrFromUcs, ULS_BUFFERFULL, "5 bytes for 5 and the NUL", UniStrFromUcs(object, bytes, (UniChar *)hello, 5));
    E(UniStrFromUcs, ULS_INVALID, "no string", UniStrFromUcs(object, bytes, NULL, ROOM));
    E(UniStrFromUcs, ULS_BADOBJECT, "no object", UniStrFromUcs(NULL, bytes, (UniChar *)hello, ROOM));
    needs("UniFreeUconvObject", UniFreeUconvObject(object));
}

static void locale_objects(void)
{
    LocaleObject locale = NULL, mixed = NULL;
    UNILCONV *money = NULL;
    UniChar *text = NULL;
    void *name = NULL;

    E(UniCreateLocaleObject, ULS_INVALID, "no locale's name", UniCreateLocaleObject(UNI_MBS_STRING_POINTER, "!?", &locale));
    E(UniCreateLocaleObject, ULS_INVALID, "no such kind of name", UniCreateLocaleObject(9, "de_DE", &locale));
    E(UniCreateLocaleObject, ULS_INVALID, "no place for the object", UniCreateLocaleObject(UNI_MBS_STRING_POINTER, "de_DE", NULL));
    E(UniCreateLocaleObject, ULS_UNSUPPORTED, "a locale Warpine does not have", UniCreateLocaleObject(UNI_MBS_STRING_POINTER, "xx_XX", &locale));
    needs("UniCreateLocaleObject", UniCreateLocaleObject(UNI_MBS_STRING_POINTER, "de_DE", &locale));
    needs("UniCreateLocaleObject of six", UniCreateLocaleObject(UNI_MBS_STRING_POINTER, "de_DE ja_JP fr_FR en_US en_US en_US", &mixed));

    E(UniQueryLocaleObject, ULS_INVALID, "no such object", UniQueryLocaleObject((LocaleObject)NOT_ONE, LC_TIME, UNI_MBS_STRING_POINTER, &name));
    E(UniQueryLocaleObject, ULS_INVALID, "no such category", UniQueryLocaleObject(locale, 99, UNI_MBS_STRING_POINTER, &name));
    E(UniQueryLocaleObject, ULS_INVALID, "no such kind of name", UniQueryLocaleObject(locale, LC_TIME, 9, &name));
    E(UniQueryLocaleObject, ULS_INVALID, "no place for it", UniQueryLocaleObject(locale, LC_TIME, UNI_MBS_STRING_POINTER, NULL));
    E(UniQueryLocaleObject, ULS_UNSUPPORTED, "one token for locales that differ", UniQueryLocaleObject(mixed, LC_ALL, UNI_TOKEN_POINTER, &name));
    needs("UniQueryLocaleObject", UniQueryLocaleObject(locale, LC_TIME, UNI_MBS_STRING_POINTER, &name));
    needs("UniFreeMem", UniFreeMem(name));
    E(UniFreeMem, ULS_BADOBJECT, "freed already", UniFreeMem(name));

    E(UniQueryLocaleInfo, ULS_BADOBJECT, "no such object", UniQueryLocaleInfo((LocaleObject)NOT_ONE, &money));
    needs("UniQueryLocaleInfo", UniQueryLocaleInfo(locale, &money));
    needs("UniFreeLocaleInfo", UniFreeLocaleInfo(money));
    E(UniFreeLocaleInfo, ULS_BADOBJECT, "freed already", UniFreeLocaleInfo(money));

    E(UniQueryLocaleItem, ULS_INVALID, "no such item", UniQueryLocaleItem(locale, 9999, &text));
    E(UniQueryLocaleItem, ULS_BADOBJECT, "no such object", UniQueryLocaleItem((LocaleObject)NOT_ONE, LOCI_sDecimal, &text));

    needs("UniFreeLocaleObject", UniFreeLocaleObject(mixed));
    needs("UniFreeLocaleObject", UniFreeLocaleObject(locale));
    E(UniFreeLocaleObject, ULS_BADOBJECT, "freed already", UniFreeLocaleObject(locale));
}

void unicode(void)
{
    code_page_objects();
    conversions();
    locale_objects();
}
