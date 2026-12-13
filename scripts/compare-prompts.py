"""Pair Chinese and prepared prompts using a desktop-exported ComfyUI API graph."""
import argparse
import copy
import csv
import json
import time
import urllib.parse
import urllib.request
from pathlib import Path

CASES = [
    ("两只橘猫躲在同一把蓝伞下", "two orange cats sheltering under one blue umbrella", "两只橘猫；一把蓝伞"),
    ("红杯在蓝书左边", "a red cup to the left of a blue book", "杯红书蓝；杯在左边"),
    ("白鸟站在黑马背上", "a white bird perched on a black horse's back", "白鸟黑马；鸟在马背上"),
    ("夜里一辆黄车穿过雨中的城市", "one yellow car driving through a rainy city at night", "黄色车；夜晚下雨"),
    ("一只狐狸，背景是雪山，不要人", "a lone fox in front of snowy mountains, uninhabited landscape", "狐狸；雪山；无人"),
    ("窗里一盏暖灯，窗外下雪", "warm lamplight indoors, snow falling outside the window", "灯在室内；雪在室外"),
    ("绿瓶里插着三朵白花", "three white flowers in a green bottle", "三朵白花；绿色瓶子"),
    ("女孩背对镜头，看着海上的月亮", "rear view of a girl watching the moon over the sea", "背影；海上月亮"),
    ("蓝色机器人把苹果递给小狗", "a blue robot handing an apple to a puppy", "机器人蓝色；递苹果给狗"),
    ("咖啡馆招牌上写着 MOON", 'a cafe sign reading "MOON"', "咖啡馆；拼写 MOON"),
]


def request(base, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(base + path, data=data, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as response:
        return response.read()


def render(base, graph):
    job = json.loads(request(base, "/prompt", {"prompt": graph}))["prompt_id"]
    deadline = time.monotonic() + 600
    while time.monotonic() < deadline:
        history = json.loads(request(base, "/history/" + job)).get(job)
        if history:
            if history.get("status", {}).get("status_str") == "error":
                raise RuntimeError(f"ComfyUI execution failed: {job}")
            for output in history["outputs"].values():
                for img in output.get("images", []):
                    if img.get("type") == "output":
                        return request(base, "/view?" + urllib.parse.urlencode(img))
        time.sleep(1)
    raise TimeoutError(job)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workflow", type=Path, default=Path(__file__).with_name("compare-workflow.json"),
                        help="desktop preset API JSON, nodes 2/3 are positive/negative")
    parser.add_argument("output", type=Path, help="new directory for images and scoring sheet")
    parser.add_argument("--url", default="http://127.0.0.1:8188")
    parser.add_argument("--prefix", help="fixed positive quality tags for both variants")
    parser.add_argument("--cases", type=Path, help="optional JSON rows [original, actual prepared prompt, criteria]")
    args = parser.parse_args()
    graph = json.loads(args.workflow.read_text(encoding="utf-8"))
    cases = json.loads(args.cases.read_text(encoding="utf-8")) if args.cases else CASES
    if any(graph[n]["class_type"] != "CLIPTextEncode" for n in ("2", "3")):
        parser.error("expected desktop preset CLIPTextEncode nodes 2 and 3")
    args.output.mkdir(parents=True, exist_ok=False)
    with (args.output / "scores.csv").open("w", encoding="utf-8-sig", newline="") as out:
        rows = csv.writer(out)
        rows.writerow(["图片", "正面词", "核对项", "各核对项是否满足"])
        for idx, (original, prepared, criteria) in enumerate(cases, 1):
            for label, prompt in (("original", original), ("prepared", prepared)):
                variant = copy.deepcopy(graph)
                template = graph["2"]["inputs"]["text"]
                if args.prefix is None and "{prompt}" in template:
                    positive = template.replace("{prompt}", prompt)
                else:
                    positive = ", ".join(filter(None, (args.prefix, prompt)))
                variant["2"]["inputs"]["text"] = positive
                name = f"{idx:02d}-{label}.png"
                (args.output / name).write_bytes(render(args.url.rstrip("/"), variant))
                rows.writerow([name, positive, criteria, ""])
                out.flush()


if __name__ == "__main__":
    main()
