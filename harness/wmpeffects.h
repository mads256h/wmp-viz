/* Minimal C definitions of the WMP visualization plug-in interface
 * (IWMPEffects / IWMPEffects2, TimedLevel), as published in the
 * Windows Media Player SDK (effects.h). */
#ifndef WMPEFFECTS_H
#define WMPEFFECTS_H

#include <windows.h>
#include <oleauto.h>
#include <stddef.h>

#define SA_BUFFER_SIZE 1024

enum PlayerState { stop_state = 0, pause_state = 1, play_state = 2 };

typedef struct tagTimedLevel {
    unsigned char frequency[2][SA_BUFFER_SIZE];
    unsigned char waveform[2][SA_BUFFER_SIZE];
    int state;
    LONGLONG timeStamp;
} TimedLevel;

/* The DLL reads `state` at offset 0x1000 (seen in CToleranceVis::Render). */
_Static_assert(offsetof(TimedLevel, state) == 0x1000, "TimedLevel.state offset");
_Static_assert(offsetof(TimedLevel, timeStamp) == 0x1008, "TimedLevel.timeStamp offset");
_Static_assert(sizeof(TimedLevel) == 0x1010, "TimedLevel size");

/* Capabilities */
#define EFFECT_CANGOFULLSCREEN   0x00000001
#define EFFECT_HASPROPERTYPAGE   0x00000002
#define EFFECT_VARIABLEFREQSTEP  0x00000004
#define EFFECT_WINDOWEDONLY      0x00000008
#define EFFECT2_FULLSCREENEXCLUSIVE 0x00000010

typedef struct IWMPEffects2 IWMPEffects2;

typedef struct IWMPEffects2Vtbl {
    /* IUnknown */
    HRESULT (STDMETHODCALLTYPE *QueryInterface)(IWMPEffects2 *, REFIID, void **);
    ULONG   (STDMETHODCALLTYPE *AddRef)(IWMPEffects2 *);
    ULONG   (STDMETHODCALLTYPE *Release)(IWMPEffects2 *);
    /* IWMPEffects */
    HRESULT (STDMETHODCALLTYPE *Render)(IWMPEffects2 *, TimedLevel *pLevels, HDC hdc, RECT *prc);
    HRESULT (STDMETHODCALLTYPE *MediaInfo)(IWMPEffects2 *, LONG lChannelCount, LONG lSampleRate, BSTR bstrTitle);
    HRESULT (STDMETHODCALLTYPE *GetCapabilities)(IWMPEffects2 *, DWORD *pdwCapabilities);
    HRESULT (STDMETHODCALLTYPE *GetTitle)(IWMPEffects2 *, BSTR *bstrTitle);
    HRESULT (STDMETHODCALLTYPE *GetPresetTitle)(IWMPEffects2 *, LONG nPreset, BSTR *bstrPresetTitle);
    HRESULT (STDMETHODCALLTYPE *GetPresetCount)(IWMPEffects2 *, LONG *pnPresetCount);
    HRESULT (STDMETHODCALLTYPE *SetCurrentPreset)(IWMPEffects2 *, LONG nPreset);
    HRESULT (STDMETHODCALLTYPE *GetCurrentPreset)(IWMPEffects2 *, LONG *pnPreset);
    HRESULT (STDMETHODCALLTYPE *DisplayPropertyPage)(IWMPEffects2 *, HWND hwndOwner);
    HRESULT (STDMETHODCALLTYPE *GoFullscreen)(IWMPEffects2 *, BOOL fFullScreen);
    HRESULT (STDMETHODCALLTYPE *RenderFullScreen)(IWMPEffects2 *, TimedLevel *pLevels);
    /* IWMPEffects2 */
    HRESULT (STDMETHODCALLTYPE *SetCore)(IWMPEffects2 *, void *pPlayer);
    HRESULT (STDMETHODCALLTYPE *Create)(IWMPEffects2 *, HWND hwndParent);
    HRESULT (STDMETHODCALLTYPE *Destroy)(IWMPEffects2 *);
    HRESULT (STDMETHODCALLTYPE *NotifyNewMedia)(IWMPEffects2 *, void *pMedia);
    HRESULT (STDMETHODCALLTYPE *OnWindowMessage)(IWMPEffects2 *, UINT msg, WPARAM wParam, LPARAM lParam, LRESULT *plResultParam);
    HRESULT (STDMETHODCALLTYPE *RenderWindowed)(IWMPEffects2 *, TimedLevel *pData, BOOL fRequiredRender);
} IWMPEffects2Vtbl;

struct IWMPEffects2 { const IWMPEffects2Vtbl *lpVtbl; };

/* {D3984C13-C3CB-48e2-8BE5-5168340B4F35} */
static const IID IID_IWMPEffects =
    {0xD3984C13, 0xC3CB, 0x48E2, {0x8B, 0xE5, 0x51, 0x68, 0x34, 0x0B, 0x4F, 0x35}};
/* {695386EC-AA3C-4618-A5E1-DD9A8B987632} */
static const IID IID_IWMPEffects2 =
    {0x695386EC, 0xAA3C, 0x4618, {0xA5, 0xE1, 0xDD, 0x9A, 0x8B, 0x98, 0x76, 0x32}};

#endif
