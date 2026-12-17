#include <jni.h>
#include <sys/mman.h>

extern "C" JNIEXPORT jobject JNICALL
Java_com_t8rin_trickle_UnlimitedSvgOps_mapAnonymous(JNIEnv *env, jobject, jint bytes) {
    void *data = mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (data == MAP_FAILED) return nullptr;
    jobject buffer = env->NewDirectByteBuffer(data, bytes);
    if (!buffer) munmap(data, bytes);
    return buffer;
}

extern "C" JNIEXPORT void JNICALL
Java_com_t8rin_trickle_UnlimitedSvgOps_unmapAnonymous(JNIEnv *env, jobject, jobject buffer) {
    munmap(env->GetDirectBufferAddress(buffer), env->GetDirectBufferCapacity(buffer));
}
