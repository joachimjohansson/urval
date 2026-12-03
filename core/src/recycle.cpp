#include <windows.h>
#include <shobjidl.h>
#include <shellapi.h>

// Windows owns both the move and the undo record. There is no filesystem-delete fallback.
extern "C" HRESULT fu_recycle(const wchar_t *const *paths, size_t count) {
    HRESULT hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    if (FAILED(hr)) return hr;

    IFileOperation *operation = nullptr;
    hr = CoCreateInstance(CLSID_FileOperation, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&operation));
    if (SUCCEEDED(hr)) {
        hr = operation->SetOperationFlags(FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD |
            FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI | FOFX_EARLYFAILURE);
        for (size_t i = 0; SUCCEEDED(hr) && i < count; i++) {
            IShellItem *item = nullptr;
            hr = SHCreateItemFromParsingName(paths[i], nullptr, IID_PPV_ARGS(&item));
            if (SUCCEEDED(hr)) {
                hr = operation->DeleteItem(item, nullptr);
                item->Release();
            }
        }
        if (SUCCEEDED(hr)) {
            hr = operation->PerformOperations();
            if (SUCCEEDED(hr)) {
                BOOL aborted = FALSE;
                hr = operation->GetAnyOperationsAborted(&aborted);
                if (SUCCEEDED(hr) && aborted) hr = HRESULT_FROM_WIN32(ERROR_CANCELLED);
            }
        }
        operation->Release();
    }
    CoUninitialize();
    return hr;
}
