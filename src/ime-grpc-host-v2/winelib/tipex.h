/* Reuse SDK base tables for declarations missing in this MinGW msctf.h.
 * These additional WinMD slots do not have independent SDK signature checks. */
#include <stddef.h>
#include <msctf.h>
/* WinMD names the struct tag; the SDK only typedefs VARIANT. */
typedef VARIANT tagVARIANT;
#ifndef __ITfTextInputProcessorEx_INTERFACE_DEFINED__
typedef struct ITfTextInputProcessorEx ITfTextInputProcessorEx;
typedef struct ITfTextInputProcessorExVtbl {
    ITfTextInputProcessorVtbl base;
    HRESULT (STDMETHODCALLTYPE *ActivateEx)(ITfTextInputProcessorEx *, ITfThreadMgr *, TfClientId, DWORD);
} ITfTextInputProcessorExVtbl;
struct ITfTextInputProcessorEx { const ITfTextInputProcessorExVtbl *lpVtbl; };
#endif

#ifndef __ITfTextLayoutSink_INTERFACE_DEFINED__
typedef struct ITfTextLayoutSink ITfTextLayoutSink;
typedef struct ITfTextLayoutSinkVtbl {
    IUnknownVtbl base;
    HRESULT (STDMETHODCALLTYPE *OnLayoutChange)(ITfTextLayoutSink *, ITfContext *, int, ITfContextView *);
} ITfTextLayoutSinkVtbl;
struct ITfTextLayoutSink { const ITfTextLayoutSinkVtbl *lpVtbl; };
#endif

/* Reverse projections check every inherited slot by name, like the SDK. */
#define IME_CANDIDATE_SLOTS(T) \
    HRESULT (STDMETHODCALLTYPE *QueryInterface)(T *, REFIID, void **); \
    ULONG (STDMETHODCALLTYPE *AddRef)(T *); \
    ULONG (STDMETHODCALLTYPE *Release)(T *); \
    HRESULT (STDMETHODCALLTYPE *GetDescription)(T *, BSTR *); \
    HRESULT (STDMETHODCALLTYPE *GetGUID)(T *, GUID *); \
    HRESULT (STDMETHODCALLTYPE *Show)(T *, BOOL); \
    HRESULT (STDMETHODCALLTYPE *IsShown)(T *, BOOL *); \
    HRESULT (STDMETHODCALLTYPE *GetUpdatedFlags)(T *, DWORD *); \
    HRESULT (STDMETHODCALLTYPE *GetDocumentMgr)(T *, ITfDocumentMgr **); \
    HRESULT (STDMETHODCALLTYPE *GetCount)(T *, UINT *); \
    HRESULT (STDMETHODCALLTYPE *GetSelection)(T *, UINT *); \
    HRESULT (STDMETHODCALLTYPE *GetString)(T *, UINT, BSTR *); \
    HRESULT (STDMETHODCALLTYPE *GetPageIndex)(T *, UINT *, UINT, UINT *); \
    HRESULT (STDMETHODCALLTYPE *SetPageIndex)(T *, UINT *, UINT); \
    HRESULT (STDMETHODCALLTYPE *GetCurrentPage)(T *, UINT *)

#ifndef __ITfCandidateListUIElement_INTERFACE_DEFINED__
typedef struct ITfCandidateListUIElement ITfCandidateListUIElement;
typedef struct ITfCandidateListUIElementVtbl {
    IME_CANDIDATE_SLOTS(ITfCandidateListUIElement);
} ITfCandidateListUIElementVtbl;
_Static_assert(offsetof(ITfCandidateListUIElementVtbl, GetUpdatedFlags) == sizeof(ITfUIElementVtbl), "UI element prefix");
struct ITfCandidateListUIElement { const ITfCandidateListUIElementVtbl *lpVtbl; };
#endif

#ifndef __ITfCandidateListUIElementBehavior_INTERFACE_DEFINED__
typedef struct ITfCandidateListUIElementBehavior ITfCandidateListUIElementBehavior;
typedef struct ITfCandidateListUIElementBehaviorVtbl {
    IME_CANDIDATE_SLOTS(ITfCandidateListUIElementBehavior);
    HRESULT (STDMETHODCALLTYPE *SetSelection)(ITfCandidateListUIElementBehavior *, UINT);
    HRESULT (STDMETHODCALLTYPE *Finalize)(ITfCandidateListUIElementBehavior *);
    HRESULT (STDMETHODCALLTYPE *Abort)(ITfCandidateListUIElementBehavior *);
} ITfCandidateListUIElementBehaviorVtbl;
_Static_assert(offsetof(ITfCandidateListUIElementBehaviorVtbl, SetSelection) == sizeof(ITfCandidateListUIElementVtbl), "candidate list prefix");
struct ITfCandidateListUIElementBehavior { const ITfCandidateListUIElementBehaviorVtbl *lpVtbl; };
#endif
#undef IME_CANDIDATE_SLOTS
