#include <windows.h>
#include <winternl.h>

__declspec(dllexport) BOOL WINAPI consume(HANDLE heap, void *ptr, int mode) {
    if (mode == 0) return HeapFree(heap, 0, ptr);
    if (mode == 1) {
        BOOL (WINAPI *fn)(HANDLE, DWORD, LPVOID) =
            (void *)GetProcAddress(GetModuleHandleA("kernel32.dll"), "HeapFree");
        return fn && fn(heap, 0, ptr);
    }
    return RtlFreeHeap(heap, 0, ptr);
}
