namespace UnityEngine;

public abstract class Behaviour : Component
{
    /// <summary>
    /// The enabled state. The property is not virtual, so a derived class that reads or writes
    /// <c>base.enabled</c> (compiled as a non-virtual call) reaches the state of the actual component.
    /// </summary>
    public bool enabled { get => EnabledState; set => EnabledState = value; }

    private protected abstract bool EnabledState { get; set; }

    // Some engine components derive from MonoBehaviour but keep native state and never register as scripts.
    public bool isActiveAndEnabled => this is MonoBehaviour script && !Disunity.Hosting.NativeBehaviourState.IsNative(this)
        ? script.IsActiveAndEnabled
        : enabled && gameObject.activeInHierarchy;
}
