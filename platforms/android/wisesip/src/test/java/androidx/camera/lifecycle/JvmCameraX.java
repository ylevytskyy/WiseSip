package androidx.camera.lifecycle;

import androidx.camera.core.CameraIdentifier;
import androidx.lifecycle.Lifecycle;
import androidx.lifecycle.LifecycleObserver;
import androidx.lifecycle.LifecycleOwner;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * A process's camera on the JVM: CameraX's own {@link LifecycleCameraRepository} decides whose use cases are active (those
 * of one lifecycle owner at a time), and {@link LifecycleCamera} stands in for what opens the camera.
 */
public final class JvmCameraX {
    /** A lifecycle owner that is resumed until it is destroyed, with its use cases, as bindToLifecycle makes them. */
    public final class Owner implements LifecycleOwner {
        private final LifecycleCamera camera = new LifecycleCamera(this);
        private final Object observer;
        private boolean destroyed;

        private Owner() throws ReflectiveOperationException {
            Class<?> type = Class.forName("androidx.camera.lifecycle.LifecycleCameraRepository$LifecycleCameraRepositoryObserver");
            Constructor<?> constructor = type.getDeclaredConstructor(LifecycleOwner.class, LifecycleCameraRepository.class);
            constructor.setAccessible(true);
            observer = constructor.newInstance(this, repository);
            LifecycleCameraRepository.Key key = new LifecycleCameraRepository.Key() {
                @Override
                public int getLifecycleOwnerHash() {
                    return 0;
                }

                @Override
                public CameraIdentifier getCameraIdentifier() {
                    return null;
                }
            };
            this.<Map<Object, Object>>field("mCameraMap").put(key, camera);
            this.<Map<Object, Object>>field("mLifecycleObserverMap").put(observer, new HashSet<>(Collections.singleton(key)));
        }

        @SuppressWarnings("unchecked")
        private <T> T field(String name) throws ReflectiveOperationException {
            Field field = LifecycleCameraRepository.class.getDeclaredField(name);
            field.setAccessible(true);
            return (T) field.get(repository);
        }

        @Override
        public Lifecycle getLifecycle() {
            return new Lifecycle() {
                @Override
                public void addObserver(LifecycleObserver observer) {
                }

                @Override
                public void removeObserver(LifecycleObserver observer) {
                }

                @Override
                public State getCurrentState() {
                    return destroyed ? State.DESTROYED : State.RESUMED;
                }
            };
        }

        /** Binds a use case beside those that this owner has, which makes this owner the active one. */
        public void bind(String name) {
            camera.bound.add(name);
            repository.setActive(this);
        }

        public void destroy() {
            destroyed = true;
            camera.bound.clear(); // what LifecycleCamera does at ON_DESTROY
            try {
                Method onDestroy = observer.getClass().getDeclaredMethod("onDestroy", LifecycleOwner.class);
                onDestroy.setAccessible(true);
                onDestroy.invoke(observer, this);
            } catch (NoSuchMethodException | IllegalAccessException | InvocationTargetException e) {
                throw new IllegalStateException(e);
            }
        }
    }

    private final LifecycleCameraRepository repository = new LifecycleCameraRepository(0);
    private final List<Owner> owners = new ArrayList<>();

    public Owner owner() {
        try {
            Owner owner = new Owner();
            owners.add(owner);
            return owner;
        } catch (ReflectiveOperationException e) {
            throw new IllegalStateException(e);
        }
    }

    public void unbind(String name) {
        LifecycleCamera.unbinding = name;
        repository.unbind(null);
        LifecycleCamera.unbinding = null;
    }

    public void unbindAll() {
        repository.unbindAll();
    }

    /** Everything that is bound, also what is suspended. */
    public Set<String> bound() {
        Set<String> names = new LinkedHashSet<>();
        for (Owner owner : owners) names.addAll(owner.camera.bound);
        return names;
    }

    /** What gets pictures: the camera is open while there is anything. */
    public Set<String> on() {
        Set<String> names = new LinkedHashSet<>();
        for (Owner owner : owners) if (!owner.camera.suspended) names.addAll(owner.camera.bound);
        return names;
    }
}
