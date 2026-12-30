/* Reuse SDK base tables for declarations missing in this MinGW msctf.h.
 * These additional WinMD slots do not have independent SDK signature checks. */
#include <msctf.h>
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

#ifndef __ITfCandidateListUIElement_INTERFACE_DEFINED__
typedef struct ITfCandidateListUIElement ITfCandidateListUIElement;
typedef struct ITfCandidateListUIElementVtbl {
    ITfUIElementVtbl base;
    HRESULT (STDMETHODCALLTYPE *GetUpdatedFlags)(ITfCandidateListUIElement *, DWORD *);
    HRESULT (STDMETHODCALLTYPE *GetDocumentMgr)(ITfCandidateListUIElement *, ITfDocumentMgr **);
    HRESULT (STDMETHODCALLTYPE *GetCount)(ITfCandidateListUIElement *, UINT *);
    HRESULT (STDMETHODCALLTYPE *GetSelection)(ITfCandidateListUIElement *, UINT *);
    HRESULT (STDMETHODCALLTYPE *GetString)(ITfCandidateListUIElement *, UINT, BSTR *);
    HRESULT (STDMETHODCALLTYPE *GetPageIndex)(ITfCandidateListUIElement *, UINT *, UINT, UINT *);
    HRESULT (STDMETHODCALLTYPE *SetPageIndex)(ITfCandidateListUIElement *, UINT *, UINT);
    HRESULT (STDMETHODCALLTYPE *GetCurrentPage)(ITfCandidateListUIElement *, UINT *);
} ITfCandidateListUIElementVtbl;
struct ITfCandidateListUIElement { const ITfCandidateListUIElementVtbl *lpVtbl; };
#endif
