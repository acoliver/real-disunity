namespace UnityEngine;

/// <summary>An Animator's state commands and members that need playback. See <see cref="Animator"/>.</summary>
public partial class Animator
{
    public Vector3 GetVector(string name) => Ignored($"GetVector({name})", Vector3.zero);
    public Vector3 GetVector(int id) => Ignored($"GetVector({id})", Vector3.zero);
    public Quaternion GetQuaternion(string name) => Ignored($"GetQuaternion({name})", Quaternion.identity);
    public Quaternion GetQuaternion(int id) => Ignored($"GetQuaternion({id})", Quaternion.identity);

    public void SetFloat(string name, float value, float dampTime, float deltaTime) => Ignored($"SetFloat({name})");
    public void SetFloat(int id, float value, float dampTime, float deltaTime) => Ignored($"SetFloat({id})");
    public void SetVector(string name, Vector3 value) => Ignored($"SetVector({name})");
    public void SetVector(int id, Vector3 value) => Ignored($"SetVector({id})");
    public void SetQuaternion(string name, Quaternion value) => Ignored($"SetQuaternion({name})");
    public void SetQuaternion(int id, Quaternion value) => Ignored($"SetQuaternion({id})");
    public void SetLayerWeight(int layerIndex, float weight) => Ignored("SetLayerWeight");

    public void Play(string stateName) => PlayByName(stateName, -1, 0f);
    public void Play(string stateName, int layer) => PlayByName(stateName, layer, 0f);
    public void Play(string stateName, int layer, float normalizedTime) => PlayByName(stateName, layer, normalizedTime);
    public void Play(int stateNameHash) => PlayByHash(stateNameHash, -1, 0f);
    public void Play(int stateNameHash, int layer) => PlayByHash(stateNameHash, layer, 0f);
    public void Play(int stateNameHash, int layer, float normalizedTime) => PlayByHash(stateNameHash, layer, normalizedTime);

    private void PlayByName(string stateName, int layer, float normalizedTime) =>
        PlayByHash(StringToHash(stateName), layer, normalizedTime, stateName);

    private void PlayByHash(int stateHash, int layer, float normalizedTime, string? argument = null)
    {
        argument ??= stateHash.ToString();
        if (LayerUnusable(layer))
        {
            Ignored($"Play({argument})");
            return;
        }
        if (Handle == 0 || !Disunity.Hosting.DisunityHost.IsLoaded)
        {
            Ignored($"Play({argument})");
            return;
        }
        try
        {
            AnimatorWorld.Play(this, stateHash, normalizedTime);
        }
        catch (Disunity.Hosting.DisunityException error)
        {
            if (logWarnings) Debug.LogWarning($"Animator.Play({argument}) was ignored: {error.Message}", this);
        }
    }
    public void PlayInFixedTime(string stateName) => PlayInFixedTimeByName(stateName, -1, 0f);
    public void PlayInFixedTime(string stateName, int layer) => PlayInFixedTimeByName(stateName, layer, 0f);
    public void PlayInFixedTime(string stateName, int layer, float fixedTime) => PlayInFixedTimeByName(stateName, layer, fixedTime);
    public void PlayInFixedTime(int stateNameHash) => PlayInFixedTimeByHash(stateNameHash, -1, 0f);
    public void PlayInFixedTime(int stateNameHash, int layer) => PlayInFixedTimeByHash(stateNameHash, layer, 0f);
    public void PlayInFixedTime(int stateNameHash, int layer, float fixedTime) => PlayInFixedTimeByHash(stateNameHash, layer, fixedTime);

    private void PlayInFixedTimeByName(string stateName, int layer, float fixedTime) =>
        PlayInFixedTimeByHash(StringToHash(stateName), layer, fixedTime, stateName);

    private void PlayInFixedTimeByHash(int stateHash, int layer, float fixedTime, string? argument = null)
    {
        argument ??= stateHash.ToString();
        if (LayerUnusable(layer))
        {
            Ignored($"PlayInFixedTime({argument})");
            return;
        }
        if (Handle == 0 || !Disunity.Hosting.DisunityHost.IsLoaded)
        {
            Ignored($"PlayInFixedTime({argument})");
            return;
        }
        try
        {
            AnimatorWorld.PlayInFixedTime(this, stateHash, fixedTime);
        }
        catch (Disunity.Hosting.DisunityException error)
        {
            if (logWarnings) Debug.LogWarning($"Animator.PlayInFixedTime({argument}) was ignored: {error.Message}", this);
        }
    }

    private static bool LayerUnusable(int layer) => layer is not 0 and not -1;

    public void CrossFade(string stateName, float normalizedTransitionDuration) => Ignored($"CrossFade({stateName})");
    public void CrossFade(string stateName, float normalizedTransitionDuration, int layer) => Ignored($"CrossFade({stateName})");
    public void CrossFade(string stateName, float normalizedTransitionDuration, int layer, float normalizedTimeOffset) => Ignored($"CrossFade({stateName})");
    public void CrossFade(string stateName, float normalizedTransitionDuration, int layer, float normalizedTimeOffset, float normalizedTransitionTime) => Ignored($"CrossFade({stateName})");
    public void CrossFade(int stateHashName, float normalizedTransitionDuration) => Ignored($"CrossFade({stateHashName})");
    public void CrossFade(int stateHashName, float normalizedTransitionDuration, int layer) => Ignored($"CrossFade({stateHashName})");
    public void CrossFade(int stateHashName, float normalizedTransitionDuration, int layer, float normalizedTimeOffset) => Ignored($"CrossFade({stateHashName})");
    public void CrossFade(int stateHashName, float normalizedTransitionDuration, int layer, float normalizedTimeOffset, float normalizedTransitionTime) => Ignored($"CrossFade({stateHashName})");
    public void CrossFadeInFixedTime(string stateName, float fixedTransitionDuration) => Ignored($"CrossFadeInFixedTime({stateName})");
    public void CrossFadeInFixedTime(string stateName, float fixedTransitionDuration, int layer) => Ignored($"CrossFadeInFixedTime({stateName})");
    public void CrossFadeInFixedTime(string stateName, float fixedTransitionDuration, int layer, float fixedTimeOffset) => Ignored($"CrossFadeInFixedTime({stateName})");
    public void CrossFadeInFixedTime(string stateName, float fixedTransitionDuration, int layer, float fixedTimeOffset, float normalizedTransitionTime) => Ignored($"CrossFadeInFixedTime({stateName})");
    public void CrossFadeInFixedTime(int stateHashName, float fixedTransitionDuration) => Ignored($"CrossFadeInFixedTime({stateHashName})");
    public void CrossFadeInFixedTime(int stateHashName, float fixedTransitionDuration, int layer) => Ignored($"CrossFadeInFixedTime({stateHashName})");
    public void CrossFadeInFixedTime(int stateHashName, float fixedTransitionDuration, int layer, float fixedTimeOffset) => Ignored($"CrossFadeInFixedTime({stateHashName})");
    public void CrossFadeInFixedTime(int stateHashName, float fixedTransitionDuration, int layer, float fixedTimeOffset, float normalizedTransitionTime) => Ignored($"CrossFadeInFixedTime({stateHashName})");
    public void ForceStateNormalizedTime(float normalizedTime) => Ignored("ForceStateNormalizedTime");

    public void Update(float deltaTime) => throw Unsupported(nameof(Update));
    public void Rebind() => throw Unsupported(nameof(Rebind));
    public void ApplyBuiltinRootMotion() => throw Unsupported(nameof(ApplyBuiltinRootMotion));
    public void WriteDefaultValues() => throw Unsupported(nameof(WriteDefaultValues));
    public void ResetControllerState(bool resetParameters) => throw Unsupported(nameof(ResetControllerState));
    public void StartPlayback() => throw Unsupported(nameof(StartPlayback));
    public void StopPlayback() => throw Unsupported(nameof(StopPlayback));
    public void StartRecording(int frameCount) => throw Unsupported(nameof(StartRecording));
    public void StopRecording() => throw Unsupported(nameof(StopRecording));
    public void SetTarget(AvatarTarget targetIndex, float targetNormalizedTime) => throw Unsupported(nameof(SetTarget));
    public void InterruptMatchTarget() => throw Unsupported(nameof(InterruptMatchTarget));
    public void InterruptMatchTarget(bool completeMatch) => throw Unsupported(nameof(InterruptMatchTarget));
    public void SetBoneLocalRotation(HumanBodyBones humanBoneId, Quaternion rotation) => throw Unsupported(nameof(SetBoneLocalRotation));

    public void MatchTarget(Vector3 matchPosition, Quaternion matchRotation, AvatarTarget targetBodyPart,
        MatchTargetWeightMask weightMask, float startNormalizedTime) => throw Unsupported(nameof(MatchTarget));

    public void MatchTarget(Vector3 matchPosition, Quaternion matchRotation, AvatarTarget targetBodyPart,
        MatchTargetWeightMask weightMask, float startNormalizedTime, float targetNormalizedTime) => throw Unsupported(nameof(MatchTarget));

    public void MatchTarget(Vector3 matchPosition, Quaternion matchRotation, AvatarTarget targetBodyPart,
        MatchTargetWeightMask weightMask, float startNormalizedTime, float targetNormalizedTime, bool completeMatch) => throw Unsupported(nameof(MatchTarget));

    public Vector3 GetIKPosition(AvatarIKGoal goal) => throw Unsupported(nameof(GetIKPosition));
    public void SetIKPosition(AvatarIKGoal goal, Vector3 goalPosition) => throw Unsupported(nameof(SetIKPosition));
    public Quaternion GetIKRotation(AvatarIKGoal goal) => throw Unsupported(nameof(GetIKRotation));
    public void SetIKRotation(AvatarIKGoal goal, Quaternion goalRotation) => throw Unsupported(nameof(SetIKRotation));
    public float GetIKPositionWeight(AvatarIKGoal goal) => throw Unsupported(nameof(GetIKPositionWeight));
    public void SetIKPositionWeight(AvatarIKGoal goal, float value) => throw Unsupported(nameof(SetIKPositionWeight));
    public float GetIKRotationWeight(AvatarIKGoal goal) => throw Unsupported(nameof(GetIKRotationWeight));
    public void SetIKRotationWeight(AvatarIKGoal goal, float value) => throw Unsupported(nameof(SetIKRotationWeight));
    public Vector3 GetIKHintPosition(AvatarIKHint hint) => throw Unsupported(nameof(GetIKHintPosition));
    public void SetIKHintPosition(AvatarIKHint hint, Vector3 hintPosition) => throw Unsupported(nameof(SetIKHintPosition));
    public float GetIKHintPositionWeight(AvatarIKHint hint) => throw Unsupported(nameof(GetIKHintPositionWeight));
    public void SetIKHintPositionWeight(AvatarIKHint hint, float value) => throw Unsupported(nameof(SetIKHintPositionWeight));
    public void SetLookAtPosition(Vector3 lookAtPosition) => throw Unsupported(nameof(SetLookAtPosition));
    public void SetLookAtWeight(float weight) => throw Unsupported(nameof(SetLookAtWeight));
    public void SetLookAtWeight(float weight, float bodyWeight) => throw Unsupported(nameof(SetLookAtWeight));
    public void SetLookAtWeight(float weight, float bodyWeight, float headWeight) => throw Unsupported(nameof(SetLookAtWeight));
    public void SetLookAtWeight(float weight, float bodyWeight, float headWeight, float eyesWeight) => throw Unsupported(nameof(SetLookAtWeight));
    public void SetLookAtWeight(float weight, float bodyWeight, float headWeight, float eyesWeight, float clampWeight) => throw Unsupported(nameof(SetLookAtWeight));
}
