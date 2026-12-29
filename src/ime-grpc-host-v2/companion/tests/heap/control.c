// Run only in a fresh isolated Wine process next to the routing-enabled DLL.
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "heap control failed: %d\n", __LINE__); ExitProcess(99); } } while (0)
static HANDLE heap;
static void *shared;
static void *handoff[4];
static DWORD WINAPI reader(void *arg) {
    for (int i = 0; i < 10000; ++i) CHECK(HeapSize(heap, 0, shared) == 40);
    handoff[(uintptr_t)arg] = HeapAlloc(heap, 0, 32);
    return 0;
}

static DWORD WINAPI wait_for_owner(void *event) {
    return WaitForSingleObject(event, 10000);
}

int main(int argc, char **argv) {
    HANDLE process = GetProcessHeap();
    void *old = HeapAlloc(process, 0, 16);
    HMODULE a = LoadLibraryA("producer.dll");
    CHECK(a);
    void *(WINAPI *produce)(HANDLE, SIZE_T) = (void *)GetProcAddress(a, "produce");
    HMODULE dll = LoadLibraryA("ime_companion.dll");
    CHECK(produce && dll);
    uint64_t (WINAPI *abi)(void) = (void *)GetProcAddress(dll, "ime_abi_v1");
    int (WINAPI *prepare)(unsigned) = (void *)GetProcAddress(dll, "ime_prepare_heap_v1");
    uint64_t (WINAPI *stats)(void) = (void *)GetProcAddress(dll, "ime_heap_stats_v1");
    CHECK(abi && prepare && stats && (abi() >> 32) == (0x494d0100 | (8 * sizeof(void *))));
    if (argc == 2 && !strcmp(argv[1], "busy")) {
        HANDLE event = CreateEventA(NULL, TRUE, FALSE, NULL);
        CHECK(event);
        HANDLE thread = CreateThread(NULL, 0, wait_for_owner, event, 0, NULL);
        CHECK(thread && prepare(40) < 0 && stats() == 0);
        CHECK(SetEvent(event) && WaitForSingleObject(thread, 10000) == WAIT_OBJECT_0);
        CHECK(CloseHandle(thread) && CloseHandle(event) && HeapFree(process, 0, old));
        puts("heap busy control: PASS");
        return 0;
    }
    CHECK(argc == 1 && stats() == 0 && prepare(0) < 0 && prepare(40) == 1 && prepare(40) < 0);
    CHECK(HeapSize(process, 0, old) == 16 && HeapFree(process, 0, old));
    HMODULE b = LoadLibraryA("consumer.dll");
    CHECK(b);
    BOOL (WINAPI *consume)(HANDLE, void *, int) = (void *)GetProcAddress(b, "consume");
    heap = HeapCreate(0, 0, 0);
    HANDLE fixed = HeapCreate(0, 0, 1048576);
    CHECK(consume && heap && fixed);
    HANDLE list[] = {process, heap, fixed};
    for (int j = 0; j < 3; ++j) {
        for (int i = 0; i < 3; ++i) {
            HANDLE h = list[j];
            uint64_t before = stats();
            unsigned char *p = produce(h, 16);
            CHECK(stats() - before == ((uint64_t)(j != 2) << 32));
            CHECK(p && p[0] == 0 && HeapValidate(h, 0, p) && HeapSize(h, 0, p) == 16);
            p[0] = 88;
            p = HeapReAlloc(h, HEAP_ZERO_MEMORY, p, 72);
            CHECK(p && p[0] == 88 && p[71] == 0 && HeapSize(h, 0, p) == 72);
            CHECK(consume(h, p, i));
        }
    }
    uint64_t before = stats();
    void *large = produce(heap, 41);
    CHECK(large && stats() == before);
    shared = produce(heap, 40);
    CHECK(shared && stats() - before == ((uint64_t)1 << 32));
    CHECK(!HeapFree(process, 0, shared) && !HeapFree(heap, 0, (char *)shared + 16));
    CHECK(!HeapReAlloc(heap, HEAP_REALLOC_IN_PLACE_ONLY, shared, 1 << 20));
    CHECK(HeapReAlloc(heap, HEAP_REALLOC_IN_PLACE_ONLY, shared, 40) == shared);
    CHECK(HeapLock(heap) && HeapValidate(heap, 0, NULL));
    PROCESS_HEAP_ENTRY entry = {0};
    unsigned found = 0;
    while (HeapWalk(heap, &entry)) {
        if (entry.lpData == shared && entry.cbData == 40) found |= 1;
        if (entry.lpData == large && entry.cbData == 41) found |= 2;
    }
    CHECK(GetLastError() == ERROR_NO_MORE_ITEMS && found == 3 && HeapUnlock(heap));
    HANDLE workers[4];
    for (uintptr_t i = 0; i < 4; ++i) {
        workers[i] = CreateThread(NULL, 0, reader, (void *)i, 0, NULL);
        CHECK(workers[i]);
    }
    CHECK(WaitForMultipleObjects(4, workers, TRUE, 15000) == WAIT_OBJECT_0);
    for (int i = 0; i < 4; ++i) {
        CHECK(CloseHandle(workers[i]) && handoff[i] && HeapFree(heap, 0, handoff[i]));
    }
    CHECK(HeapFree(heap, 0, shared) && !HeapFree(heap, 0, shared));
    CHECK(HeapFree(heap, 0, large));
    CHECK(produce(heap, 16) && HeapDestroy(heap) && HeapDestroy(fixed));
    for (int i = 0; i < 140; ++i) {
        HANDLE next = HeapCreate(0, 0, 0);
        before = stats();
        CHECK(next && produce(next, 24) && stats() - before == ((uint64_t)1 << 32));
        CHECK(HeapDestroy(next));
    }
    // Pressure is bounded by the exclusive arena, not machine-wide OOM.
    void **blocks = VirtualAlloc(NULL, 600000 * sizeof(void *), MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    CHECK(blocks);
    unsigned count = 0;
    uint32_t fallbacks = (uint32_t)stats();
    while ((uint32_t)stats() == fallbacks) {
        CHECK(count < 600000);
        blocks[count] = produce(process, 40);
        CHECK(blocks[count] && HeapSize(process, 0, blocks[count]) == 40);
        ++count;
    }
    while (count) CHECK(HeapFree(process, 0, blocks[--count]));
    CHECK(VirtualFree(blocks, 0, MEM_RELEASE));
    before = stats();
    unsigned char *p = produce(process, 16);
    CHECK(p && stats() - before == ((uint64_t)1 << 32));
    p[0] = 77;
    CHECK(!HeapReAlloc(process, 0, p, SIZE_MAX));
    CHECK(HeapSize(process, 0, p) == 16 && p[0] == 77);
    p = HeapReAlloc(process, HEAP_ZERO_MEMORY, p, 33 << 20);
    CHECK(p && p[0] == 77 && p[(33 << 20) - 1] == 0);
    CHECK(HeapFree(process, 0, p));
    puts("heap control: PASS");
    return 0;
}
