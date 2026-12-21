package androidx.camera.lifecycle;

import androidx.camera.core.SessionConfig;
import androidx.camera.core.UseCase;
import androidx.camera.core.internal.CameraUseCaseAdapter;
import androidx.lifecycle.LifecycleOwner;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

/**
 * Stands in, in the unit tests only, for CameraX's class of this name, which needs Android: the test classes come before
 * CameraX's. It notes the names of what is bound, and whether the {@link LifecycleCameraRepository} has suspended it.
 */
public final class LifecycleCamera {
    /** What the {@link LifecycleCameraRepository#unbind} that runs takes away. */
    static String unbinding;

    final Set<String> bound = new LinkedHashSet<>();
    boolean suspended;
    private final LifecycleOwner owner;

    LifecycleCamera(LifecycleOwner owner) {
        this.owner = owner;
    }

    public LifecycleOwner getLifecycleOwner() {
        return owner;
    }

    public CameraUseCaseAdapter getCameraUseCaseAdapter() {
        return null;
    }

    public List<UseCase> getUseCases() {
        List<UseCase> useCases = new ArrayList<>();
        for (String ignored : bound) useCases.add(null);
        return useCases;
    }

    void unbind(SessionConfig ignored) {
        bound.remove(unbinding);
    }

    void unbindAll() {
        bound.clear();
    }

    public void suspend() {
        suspended = true;
    }

    public void unsuspend() {
        suspended = false;
    }

    void release() {
        bound.clear();
    }
}
