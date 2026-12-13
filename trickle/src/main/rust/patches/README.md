# Rust dependency patches

These patches add cooperative cancellation inside the pinned upstream codecs and NTSC effect. The JNI wrappers poll the calling thread, and the patches let the algorithms stop while work is in progress.

Run `sh build.sh test` from the parent directory for the Rust tests and `sh build.sh` to rebuild `libtrickle_rust.so` for all supported ABIs. The codecs and NTSC share one Rust runtime and Rayon pool to stay within Android’s limit of 128 pthread keys per process. The script applies each patch to a temporary copy of the dependency. Include the patches and rebuilt JNI binaries when committing an update.
