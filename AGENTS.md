## Writing style

- No AI-isms, no emdashes.
- No complex, overly complicated sentences. One idea per sentence.
- Speak plainly and concisely.
- This is meant for humans to read and understand easily.
- Avoid technical jargon except where it makes sense.
- Write like the rest of the guide. Read a nearby chapter before adding a new one.
- Keep the guide writing styles consistent with each other.

## Build

```bash
pip install zensical==0.1.5
python scripts/build_site.py
python -m http.server -d build 8000
```

Live preview of one guide:

```bash
cd step-by-step-vulkan && zensical serve
```

## OpenXR Runtime guide
The OpenXR 1.1 spec is present at ../xrspec.html
