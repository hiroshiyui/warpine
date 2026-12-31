/* SPDX-License-Identifier: GPL-3.0-or-later */
/* drag.c - the errors of the calls on drag and drop. */
#include <string.h>
#include "pm_errors.h"

#define NO_INFO  ((PDRAGINFO)BAD)
#define NO_ITEM  ((PDRAGITEM)BAD)
#define TOO_MANY 100000

/* What the calls that take a DRAGINFO answer when there is no such. */
static void no_draginfo(void)
{
    DRAGITEM item;
    P(DrgAccessDraginfo, PMERR_ACCESS_DENIED, "no such DRAGINFO", !DrgAccessDraginfo(NO_INFO));
    P(DrgPushDraginfo, PMERR_ACCESS_DENIED, "no such DRAGINFO", !DrgPushDraginfo(NO_INFO, client));
    P(DrgFreeDraginfo, PMERR_MEMORY_DEALLOCATION_ERR, "no such DRAGINFO", !DrgFreeDraginfo(NO_INFO));
    P(DrgReallocDraginfo, PMERR_INVALID_PARAMETERS, "no such DRAGINFO", DrgReallocDraginfo(NO_INFO, 1) == NULL);
    P(DrgDeleteDraginfoStrHandles, PMERR_INVALID_PARAMETERS, "no such DRAGINFO", !DrgDeleteDraginfoStrHandles(NO_INFO));
    P(DrgQueryDragitem, PMERR_INVALID_PARAMETERS, "no such DRAGINFO", !DrgQueryDragitem(NO_INFO, sizeof item, &item, 0));
    P(DrgSetDragitem, PMERR_INVALID_PARAMETERS, "no such DRAGINFO", !DrgSetDragitem(NO_INFO, &item, sizeof item, 0));
    P(DrgQueryDragitemCount, PMERR_INVALID_PARAMETERS, "no such DRAGINFO", DrgQueryDragitemCount(NO_INFO) == 0);
    P(DrgQueryDragitemPtr, PMERR_INVALID_PARAMETERS, "no such DRAGINFO", DrgQueryDragitemPtr(NO_INFO, 0) == NULL);
    P(DrgSetDragImage, PMERR_ACCESS_DENIED, "no such DRAGINFO", !DrgSetDragImage(NO_INFO, NULL, 0, NULL));
    P(DrgDrag, PMERR_INVALID_PARAMETERS, "no such DRAGINFO", DrgDrag(client, NO_INFO, NULL, 0, VK_ENDDRAG, NULL) == NULLHANDLE);
    P(DrgLazyDrag, PMERR_INVALID_PARAMETERS, "no such DRAGINFO", !DrgLazyDrag(client, NO_INFO, NULL, 0, NULL));
}

/* What the calls that take a DRAGITEM answer for `item`. */
static void bad_item(PDRAGITEM item, const char *when)
{
    CHAR text[20];
    PCSZ name = (PCSZ)"Text";
    P(DrgQueryDraginfoPtrFromDragitem, PMERR_INVALID_PARAMETERS, when, DrgQueryDraginfoPtrFromDragitem(item) == NULL);
    P(DrgVerifyType, PMERR_INVALID_PARAMETERS, when, !DrgVerifyType(item, name));
    P(DrgVerifyTrueType, PMERR_INVALID_PARAMETERS, when, !DrgVerifyTrueType(item, name));
    P(DrgVerifyTypeSet, PMERR_INVALID_PARAMETERS, when, !DrgVerifyTypeSet(item, name, sizeof text, (PSZ)text));
    P(DrgVerifyRMF, PMERR_INVALID_PARAMETERS, when, !DrgVerifyRMF(item, name, name));
    P(DrgVerifyNativeRMF, PMERR_INVALID_PARAMETERS, when, !DrgVerifyNativeRMF(item, name));
    P(DrgQueryTrueType, PMERR_INVALID_PARAMETERS, when, !DrgQueryTrueType(item, sizeof text, (PSZ)text));
    P(DrgQueryTrueTypeLen, PMERR_INVALID_PARAMETERS, when, DrgQueryTrueTypeLen(item) == 0);
    P(DrgQueryNativeRMF, PMERR_INVALID_PARAMETERS, when, !DrgQueryNativeRMF(item, sizeof text, (PCHAR)text));
    P(DrgQueryNativeRMFLen, PMERR_INVALID_PARAMETERS, when, DrgQueryNativeRMFLen(item) == 0);
}

static void strings(void)
{
    CHAR text[20] = "x";
    HSTR gone = DrgAddStrHandle((PCSZ)"gone");
    needs("a string handle", gone != NULLHANDLE && DrgDeleteStrHandle(gone));
    P(DrgAddStrHandle, PMERR_INVALID_PARAMETERS, "no string", DrgAddStrHandle(NULL) == NULLHANDLE);
    P(DrgDeleteStrHandle, PMERR_INVALID_PARAMETERS, "a handle already deleted", !DrgDeleteStrHandle(gone));
    P(DrgQueryStrName, PMERR_INVALID_PARAMETERS, "a handle already deleted",
      DrgQueryStrName(gone, sizeof text, (PSZ)text) == 0 && text[0] == '\0');
    P(DrgQueryStrNameLen, PMERR_INVALID_PARAMETERS, "a handle already deleted", DrgQueryStrNameLen(gone) == 0);
}

/* The calls on an item of a DRAGINFO that is there. */
static void items(PDRAGINFO info, PDRAGITEM item)
{
    DRAGITEM copy;
    CHAR text[20];
    P(DrgAllocDraginfo, PMERR_INVALID_PARAMETERS, "no items", DrgAllocDraginfo(0) == NULL);
    P(DrgAllocDraginfo, PMERR_INVALID_PARAMETERS, "too many items", DrgAllocDraginfo(TOO_MANY) == NULL);
    P(DrgReallocDraginfo, PMERR_INVALID_PARAMETERS, "no items", DrgReallocDraginfo(info, 0) == NULL);
    P(DrgQueryDragitem, PMERR_INVALID_PARAMETERS, "no such item", !DrgQueryDragitem(info, sizeof copy, &copy, 7));
    P(DrgQueryDragitem, PMERR_INVALID_PARAMETERS, "no room", !DrgQueryDragitem(info, 0, &copy, 0));
    P(DrgSetDragitem, PMERR_INVALID_PARAMETERS, "no such item", !DrgSetDragitem(info, &copy, sizeof copy, 7));
    P(DrgQueryDragitemPtr, PMERR_INVALID_PARAMETERS, "no such item", DrgQueryDragitemPtr(info, 7) == NULL);
    bad_item(NO_ITEM, "no such item");

    P(DrgVerifyType, PMERR_INVALID_PARAMETERS, "no type", !DrgVerifyType(item, NULL));
    P(DrgVerifyTrueType, PMERR_INVALID_PARAMETERS, "no type", !DrgVerifyTrueType(item, NULL));
    P(DrgVerifyTypeSet, PMERR_INVALID_PARAMETERS, "no type", !DrgVerifyTypeSet(item, NULL, sizeof text, (PSZ)text));
    P(DrgVerifyNativeRMF, PMERR_INVALID_PARAMETERS, "no mechanism and format", !DrgVerifyNativeRMF(item, NULL));
    P(DrgQueryTrueType, PMERR_INVALID_PARAMETERS, "no memory for the type", !DrgQueryTrueType(item, sizeof text, NULL));
    P(DrgQueryNativeRMF, PMERR_INVALID_PARAMETERS, "no memory for them", !DrgQueryNativeRMF(item, sizeof text, NULL));
}

static void transfers(void)
{
    P(DrgAllocDragtransfer, PMERR_PARAMETER_OUT_OF_RANGE, "none, or too many",
      DrgAllocDragtransfer(0) == NULL && DrgAllocDragtransfer(TOO_MANY) == NULL);
    P(DrgFreeDragtransfer, PMERR_MEMORY_DEALLOCATION_ERR, "no such DRAGTRANSFER", !DrgFreeDragtransfer((PDRAGTRANSFER)BAD));
    P(DrgSendTransferMsg, PMERR_INVALID_HWND, "no such window",
      DrgSendTransferMsg(BAD_HWND, DM_ENDCONVERSATION, NULL, NULL) == NULL);
    P(DrgPostTransferMsg, PMERR_INVALID_HWND, "no such window",
      !DrgPostTransferMsg(BAD_HWND, DM_RENDERCOMPLETE, NULL, DMFL_RENDEROK, 0, FALSE));
}

/* Beginning a drag, and what is for a drag under way. */
static void drags(PDRAGINFO info)
{
    PDRAGIMAGE no_image = NULL;
    DRAGIMAGE image;
    HPOINTER icon = WinQuerySysPointer(HWND_DESKTOP, SPTR_FILE, FALSE);
    PCSZ files[1] = { (PCSZ)"C:\\ONE.TXT" };
    POINTL at = { 10, 10 };

    memset(&image, 0, sizeof image);
    image.cb = sizeof image;
    image.hImage = icon;
    image.fl = DRG_ICON;

    P(DrgDrag, PMERR_INVALID_HWND, "no such window", DrgDrag(BAD_HWND, info, no_image, 0, VK_ENDDRAG, NULL) == NULLHANDLE);
    P(DrgDrag, PMERR_INVALID_PARAMETERS, "a key that ends no drag", DrgDrag(client, info, no_image, 0, VK_F1, NULL) == NULLHANDLE);
    P(DrgDragFiles, PMERR_INVALID_HWND, "no such window",
      !DrgDragFiles(BAD_HWND, files, NULL, NULL, 1, NULLHANDLE, VK_ENDDRAG, FALSE, 0));
    P(DrgDragFiles, PMERR_INVALID_PARAMETERS, "no files",
      !DrgDragFiles(client, NULL, NULL, NULL, 0, NULLHANDLE, VK_ENDDRAG, FALSE, 0));
    P(DrgLazyDrag, PMERR_INVALID_HWND, "no such window", !DrgLazyDrag(BAD_HWND, info, no_image, 0, NULL));
    P(DrgAcceptDroppedFiles, PMERR_INVALID_HWND, "no such window", !DrgAcceptDroppedFiles(BAD_HWND, NULL, NULL, DO_COPY, 0));
    P(DrgAcceptDroppedFiles, PMERR_INVALID_PARAMETERS, "an operation other than copying and moving",
      !DrgAcceptDroppedFiles(client, NULL, NULL, DO_LINK, 0));
    P(DrgPushDraginfo, PMERR_INVALID_HWND, "no such window", !DrgPushDraginfo(info, BAD_HWND));

    P(DrgGetPS, PMERR_INVALID_HWND, "no such window", DrgGetPS(BAD_HWND) == NULLHANDLE);
    P(DrgGetPS, PMERR_NOT_DRAGGING, "no drag is in progress", DrgGetPS(client) == NULLHANDLE);
    P(DrgReleasePS, PMERR_INV_HPS, "no such space", !DrgReleasePS((HPS)BAD));
    P(DrgSetDragPointer, PMERR_INVALID_HPTR, "no such pointer", !DrgSetDragPointer(info, (HPOINTER)BAD));
    P(DrgSetDragPointer, PMERR_NOT_DRAGGING, "no drag of the DRAGINFO is in progress", !DrgSetDragPointer(info, icon));
    P(DrgSetDragImage, PMERR_INVALID_PARAMETERS, "no picture", !DrgSetDragImage(info, NULL, 0, NULL));
    P(DrgSetDragImage, PMERR_NOT_DRAGGING, "no drag of the DRAGINFO is in progress", !DrgSetDragImage(info, &image, 1, NULL));
    P(DrgCancelLazyDrag, PMERR_NOT_DRAGGING, "no lazy drag is in progress", !DrgCancelLazyDrag());
    P(DrgLazyDrop, PMERR_NOT_DRAGGING, "no lazy drag is in progress", !DrgLazyDrop(client, DO_COPY, &at));

    /* What a lazy drag that goes on keeps from starting. */
    needs("a lazy drag", DrgLazyDrag(client, info, no_image, 0, NULL));
    P(DrgDrag, PMERR_ALREADY_DRAGGING, "a drag is in progress", DrgDrag(client, info, no_image, 0, VK_ENDDRAG, NULL) == NULLHANDLE);
    P(DrgDragFiles, PMERR_ALREADY_DRAGGING, "a drag is in progress",
      !DrgDragFiles(client, files, NULL, NULL, 1, NULLHANDLE, VK_ENDDRAG, FALSE, 0));
    P(DrgLazyDrop, PMERR_INVALID_HWND, "no such window", !DrgLazyDrop(BAD_HWND, DO_COPY, &at));
    P(DrgLazyDrop, PMERR_INVALID_PARAMETERS, "no such operation", !DrgLazyDrop(client, 0x7777, &at));
    needs("the lazy drag's end", DrgCancelLazyDrag());
}

void drag(void)
{
    PDRAGINFO info = DrgAllocDraginfo(1);
    PDRAGITEM item = DrgQueryDragitemPtr(info, 0);
    needs("a DRAGINFO", info != NULL && item != NULL);
    item->hstrType = DrgAddStrHandle((PCSZ)"Text");
    item->hstrRMF = DrgAddStrHandle((PCSZ)"<DRM_OS2FILE,DRF_TEXT>");
    no_draginfo();
    strings();
    items(info, item);
    transfers();
    drags(info);
    needs("the DRAGINFO's end", DrgDeleteDraginfoStrHandles(info) && DrgFreeDraginfo(info));
}
