# PP-OCRv6 离线模型

Pro 默认不附带模型。用户手动选择档位并下载后，即可离线识别。Lite 不包含 OCR 功能。

| 档位 | 总字节数 | 下载大小 | 二进制大小 | 识别字典 |
| --- | ---: | ---: | ---: | ---: |
| Tiny | 6,270,385 | 6.27 MB | 5.98 MiB | [6,904 项](https://huggingface.co/PaddlePaddle/PP-OCRv6_tiny_rec_onnx/resolve/2612ab37152ae0a677521bae4e1e3d4fb4cf7c30/inference.yml) |
| Small | 31,114,837 | 31.11 MB | 29.67 MiB | [18,708 项](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.yml) |
| Medium | 138,662,763 | 138.66 MB | 132.24 MiB | [18,708 项](https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_rec_onnx/resolve/50c7eacafc52fa7bcf4194e8cd08e46f8558504b/inference.yml) |

各档独立保存检测、识别模型和字典，可同时安装。Small 和 Medium 使用相同的字典，各自保存一份。表中大小包括字典。2026-12-14 已将每份字典逐项对照相应识别模型的 `inference.yml`，字符和顺序均一致。

## 文件来源与校验

模型来自 PaddlePaddle 官方仓库，按提交固定版本。字典来自 PaddleOCR v3.7.0。所有文件仅重命名，内容保持原样。下载使用 HTTPS，遵循用户的代理设置。下载后和加载前都会核对文件大小和 SHA-256。重新下载时，校验通过的文件会保留。

| 档位 | 本地文件 | 上游原件 | 字节数 | SHA-256 |
| --- | --- | --- | ---: | --- |
| Tiny | `det.onnx` | [文字检测](https://huggingface.co/PaddlePaddle/PP-OCRv6_tiny_det_onnx/resolve/2ba1506c0380b8f0b03dd142459aac66d4421f6c/inference.onnx) | 1,780,590 | `193bab7a04fca699a6c82e6abb5b81bdb28177f0abd4062552b04908dafb19f8` |
| Tiny | `rec.onnx` | [文字识别](https://huggingface.co/PaddlePaddle/PP-OCRv6_tiny_rec_onnx/resolve/2612ab37152ae0a677521bae4e1e3d4fb4cf7c30/inference.onnx) | 4,462,639 | `9ef676d6ed3c88256a2d92c640c44f25b0c40947e111b14b8be8f594091563e6` |
| Tiny | `dict.txt` | [PaddleOCR v3.7.0 字典](https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/v3.7.0/ppocr/utils/dict/ppocrv6_tiny_dict.txt) | 27,156 | `c5cbe34ef40c29c4df07ed012bf96569cb69a2d2a01a07027e9f13cb832bd9cd` |
| Small / Medium | `dict.txt` | [PaddleOCR v3.7.0 字典](https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/v3.7.0/ppocr/utils/dict/ppocrv6_dict.txt) | 74,947 | `b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d` |
| Small | `det.onnx` | [文字检测](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/resolve/28fe5895c24fd108c19eb3e8479f4ab385fbfc62/inference.onnx) | 9,880,512 | `d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e` |
| Small | `rec.onnx` | [文字识别](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.onnx) | 21,159,378 | `5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634` |
| Medium | `det.onnx` | [文字检测](https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_det_onnx/resolve/61323801669c338b7891481ec7bac61ce31b576a/inference.onnx) | 62,032,837 | `eb13b44b25bb36f89528b68720af8a61d9cf381176107f465db1757b65d086e1` |
| Medium | `rec.onnx` | [文字识别](https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_rec_onnx/resolve/50c7eacafc52fa7bcf4194e8cd08e46f8558504b/inference.onnx) | 76,554,979 | `9c09abf0957f7968c7586464b7397b84ad2387a0497a351af40e9acc71b673ba` |

## 许可

六个模型和两份字典均采用 Apache License 2.0。随 Pro 分发时请附上[许可证原文及版权声明](LICENSE-2.0.txt)。

上游许可见 Tiny [检测](https://huggingface.co/PaddlePaddle/PP-OCRv6_tiny_det_onnx)、[识别](https://huggingface.co/PaddlePaddle/PP-OCRv6_tiny_rec_onnx)，Small [检测](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx)、[识别](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx)，Medium [检测](https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_det_onnx)、[识别](https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_rec_onnx)，以及 [PaddleOCR 字典许可证](https://github.com/PaddlePaddle/PaddleOCR/blob/v3.7.0/LICENSE)。
