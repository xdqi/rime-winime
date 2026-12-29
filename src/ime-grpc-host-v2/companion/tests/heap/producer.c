#include <windows.h>

__declspec(dllexport) void *WINAPI produce(HANDLE heap, SIZE_T len) {
    return HeapAlloc(heap, HEAP_ZERO_MEMORY, len);
}
