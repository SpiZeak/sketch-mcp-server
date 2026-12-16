import sys, json, os
sys.path.insert(0, ".")
from client import Server
FILES = {
  "ecom": os.path.expanduser("~/Designs/malmbergs/Malmbergs – E-commerce Design.sketch"),
  "ds": os.path.expanduser("~/Designs/malmbergs/Malmbergs – Design System.sketch"),
  "fixture": "/home/max/Projects/rust/sketch-mcp-server/tests/fixtures/test.sketch",
  "modern": "/home/max/Projects/rust/sketch-mcp-server/tests/fixtures/modern",
}
def first(s, **kw):
    ok, v, _ = s.call("listNodes", limit=1, **kw)
    return v["nodes"][0]["id"] if ok and v.get("nodes") else None
rows = []
for name, path in FILES.items():
    s = Server()
    def run(tool, **args):
        ok, v, info = s.call(tool, **args)
        err = "" if ok else (v if isinstance(v, str) else json.dumps(v))[:140]
        rows.append((name, tool, ok, round(info["time"], 3), info["bytes"], len(info["images"]), err, json.dumps(args, ensure_ascii=False)[:60]))
        return ok, v
    ok, loaded = run("loadSketchByPath", path=path)
    page = loaded["pageList"][0]["id"] if ok else None
    ids = {k: first(s, type=k) for k in ("text", "symbolInstance", "bitmap", "frame", "artboard", "symbolMaster", "rectangle", "shapePath", "group")}
    run("listPages")
    run("getNodesSummary")
    run("getNodesSummary", groupBy="style", includeStats=True)
    run("getDocumentStructure")
    run("getDocumentStructure", maxDepth=2, summaryMode=True)
    run("getPageStructure", pageId=page)
    run("getPageStructure", pageId=page, maxDepth=3)
    run("listNodes")
    run("listNodesByPage", pageId=page, type="text")
    run("findNodesByName", name="a", limit=500)
    run("getSymbolMasters", limit=1000)
    run("getSymbolInstances", limit=1000)
    run("getDesignTokens")
    run("getDesignTokens", format="css")
    for kind, nid in ids.items():
        if not nid: continue
        run("getNodeInfo", nodeId=nid)
        run("getNodePosition", nodeId=nid)
        run("getNodeCss", nodeId=nid)
        run("renderNodeAsBase64", nodeId=nid)
        run("renderNodeAsBase64", nodeId=nid, format="svg")
    if ids["symbolInstance"]:
        run("getSymbolInstanceStyles", instanceId=ids["symbolInstance"])
    ok, masters = s.call("getSymbolMasters", limit=1)[:2]
    if ok and masters.get("masters"):
        sid = masters["masters"][0]["symbolID"]
        run("getSymbolMasterBySymbolID", symbolID=sid)
        run("getComponentSpec", symbolID=sid)
    run("renderNodeAsBase64", nodeId=page)
    s.close()
json.dump(rows, open("sweep.json", "w"))
for r in rows:
    flag = "" if r[2] else "  <-- ERROR"
    slow = "  <-- SLOW" if r[3] > 2 else ""
    big = "  <-- >200KB" if r[4] > 200_000 else ""
    if flag or slow or big:
        print(f"{r[0]:8} {r[1]:26} {r[3]:7.3f}s {r[4]:>9}B {r[7]}{flag}{slow}{big} {r[6]}")
print("calls:", len(rows), "errors:", sum(not r[2] for r in rows))
