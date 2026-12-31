# Images

Creates a picture from a description and changes pictures attached to a chat,
with an image server you run or a provider you choose. The app contains no model.

See the [user guide](https://manuelzierl.github.io/kestral/user-guide.html#optional-images)
for setup, costs and limits.

Install it through **Apps → Install an app → Public Git URL**:

```text
https://github.com/ManuelZierl/kestral/tree/main/apps/images
```

It needs Node.js 22 on the Kestral host and runs unsandboxed, because it has to
reach the image server. The host must allow unsafe native backends.

## A local server

[stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp) offers the
image API that this app uses, on the address it presets:

```sh
sd-server -m sd_turbo.gguf --steps 1 --cfg-scale 1
```

The steps and the scale suit SD-Turbo; other models need their own. Choose 512
pixels in the settings for it.

## What it does

| Capability | Request to the server |
|---|---|
| `images.generate` | `POST /images/generations` with `prompt`, `n`, `size`, and `model` and `quality` if set |
| `images.edit` | `POST /images/edits` with the same fields except `size`, and each picture as `image[]` |

- One call makes one picture of at most 5 MiB. It is never repeated on its own.
- The server answers with `b64_json`. For a provider the app also follows an
  `https://` link, without the API key.
- Pictures become artifacts of Kestral with the description, server, model and
  reported usage. The app itself stores only the number of pictures it asked a
  provider for this month, in `sent.json` of its data folder.

## Test

```sh
npm test
```

MIT licensed; see [LICENSE](LICENSE).
