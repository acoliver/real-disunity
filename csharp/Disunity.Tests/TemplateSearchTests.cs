using Disunity.Hosting;
using UnityEngine;

internal static class TemplateSearchTests
{
    [ManagedTest("TemplateSearchTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 257)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            TemplateSearchesFindActiveChildren();
            SceneSearchesStartAtTheCallerNotAtTheRoot();
            InactiveCloneSearchesFindItsActiveSubtree();
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void TemplateSearchesFindActiveChildren()
    {
        using var templates = DisunityHost.BeginConstruction();
        var root = templates.CreateGameObject();
        var shown = templates.CreateGameObject();
        var hidden = templates.CreateGameObject();
        var below = templates.CreateGameObject();
        shown.transform.SetParent(root.transform);
        hidden.transform.SetParent(root.transform);
        below.transform.SetParent(hidden.transform);
        var rootGroup = root.AddComponent<CanvasGroup>();
        var shownFilter = shown.AddComponent<MeshFilter>();
        hidden.AddComponent<MeshFilter>();
        below.AddComponent<MeshFilter>();
        hidden.SetActive(false);
        Expect.That(!root.activeInHierarchy, "a template is not in the scene");
        Expect.That(ReferenceEquals(root.GetComponentInChildren<MeshFilter>(), shownFilter), "a template search finds its active child");
        Expect.Equal(1, root.GetComponentsInChildren<MeshFilter>().Length, "an inactive template child and its subtree are skipped");
        Expect.Equal(3, root.GetComponentsInChildren<MeshFilter>(true).Length, "including inactive finds every filter");
        Expect.That(ReferenceEquals(shown.GetComponentInParent<CanvasGroup>(), rootGroup), "a template child finds its parent's component");
        Expect.That(ReferenceEquals(below.GetComponentInParent<CanvasGroup>(), rootGroup), "an object under an inactive template child still finds the active root's component");
        Expect.That(below.GetComponentInParent<MeshFilter>() == null, "the inactive ancestors' filters are skipped");
        Expect.Equal(2, below.GetComponentsInParent<MeshFilter>(true).Length, "including inactive finds the filters up the chain");
        Expect.That(ReferenceEquals(hidden.GetComponentInChildren<MeshFilter>(), hidden.GetComponent<MeshFilter>()),
            "a search from an inactive template object finds the object's own filter");
        Console.WriteLine("PASS: searches on a template count objects whose chain is active themselves");
    }

    private static void SceneSearchesStartAtTheCallerNotAtTheRoot()
    {
        var root = new GameObject("scene search root");
        var child = new GameObject("scene search child");
        var grandchild = new GameObject("scene search grandchild");
        child.transform.SetParent(root.transform);
        grandchild.transform.SetParent(child.transform);
        var filter = child.AddComponent<MeshFilter>();
        var deep = grandchild.AddComponent<MeshFilter>();
        Expect.That(ReferenceEquals(root.GetComponentInChildren<MeshFilter>(), filter), "an active scene child is found");
        root.SetActive(false);
        Expect.That(ReferenceEquals(root.GetComponentInChildren<MeshFilter>(), filter), "an inactive caller still finds its active descendants (gpujob 001513: an Old World menu button cloned from an inactive template)");
        Expect.That(ReferenceEquals(child.GetComponentInChildren<MeshFilter>(), filter), "an active object under an inactive parent still finds its own components");
        Expect.Equal(2, child.GetComponentsInChildren<MeshFilter>().Length, "and its active descendants");
        grandchild.SetActive(false);
        Expect.That(ReferenceEquals(child.GetComponentInChildren<MeshFilter>(), filter) && child.GetComponentsInChildren<MeshFilter>().Length == 1,
            "an inactive descendant and its subtree are still skipped");
        Expect.That(ReferenceEquals(root.GetComponentInChildren<MeshFilter>(true), filter), "including inactive still finds it");
        Expect.That(ReferenceEquals(grandchild.GetComponentInChildren<MeshFilter>(true), deep), "including inactive finds an inactive object's own component");
        child.SetActive(false);
        Expect.That(ReferenceEquals(child.GetComponentInChildren<MeshFilter>(), filter), "an object that is inactive itself still finds its own components and its active subtree");
        Expect.Equal(1, child.GetComponentsInChildren<MeshFilter>().Length, "its inactive descendant and the descendant below it stay skipped");
        UnityEngine.Object.Destroy(root);
        Console.WriteLine("PASS: a scene search from an object under an inactive parent finds the object's active subtree");
    }

    // Old World's Popup.SetOptions clones each menu button from an inactive template and looks up the label text on
    // the clone before activating it (gpujob 001513); the original labels those buttons.
    private static void InactiveCloneSearchesFindItsActiveSubtree()
    {
        using var templates = DisunityHost.BeginConstruction();
        var template = templates.CreateGameObject();
        var label = templates.CreateGameObject();
        var hidden = templates.CreateGameObject();
        var underHidden = templates.CreateGameObject();
        label.name = "label";
        hidden.name = "hidden";
        label.transform.SetParent(template.transform);
        hidden.transform.SetParent(template.transform);
        underHidden.transform.SetParent(hidden.transform);
        template.AddComponent<CanvasGroup>();
        label.AddComponent<MeshFilter>();
        hidden.AddComponent<MeshFilter>();
        underHidden.AddComponent<MeshFilter>();
        hidden.SetActive(false);
        template.SetActive(false);
        var clone = UnityEngine.Object.Instantiate(template);
        var cloneLabel = clone.transform.Find("label")!.gameObject;
        var filter = cloneLabel.GetComponent<MeshFilter>();
        var group = clone.GetComponent<CanvasGroup>();
        Expect.That(!clone.activeSelf && cloneLabel.activeSelf, "only the label is active on the path from the clone");
        Expect.That(filter != null && ReferenceEquals(clone.GetComponentInChildren<MeshFilter>(), filter),
            "the inactive clone finds its active child's component");
        Expect.Equal(1, clone.GetComponentsInChildren<MeshFilter>().Length, "the inactive child and the object below it are skipped");
        Expect.That(group != null && ReferenceEquals(clone.GetComponentInChildren<CanvasGroup>(), group),
            "the inactive clone finds its own component");
        var results = new List<MeshFilter>();
        clone.transform.GetComponentsInChildren(results);
        Expect.That(results.Count == 1 && ReferenceEquals(results[0], filter),
            "the component list search on an inactive clone returns only its active child's filter");
        Expect.That(ReferenceEquals(group!.GetComponentInChildren(typeof(MeshFilter)), filter),
            "the component type search starts at the same inactive caller");
        Expect.Equal(3, clone.GetComponentsInChildren<MeshFilter>(true).Length, "including inactive finds every filter");
        UnityEngine.Object.Destroy(clone);
        Console.WriteLine("PASS: a search from an inactive clone finds the clone's active subtree");
    }
}
