<h1 align="center"><img src="crates/tempest-ui/assets/brand/tempest-app-icon.svg" width="56" valign="middle" alt=""> Tempest</h1>
<p align="center">
  <a href="#giấy-phép"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue?style=flat" alt="License MIT OR Apache-2.0"></a>
  <img src="https://img.shields.io/badge/platform-macOS-555555?style=flat" alt="Platform macOS">
  <img src="https://img.shields.io/badge/Rust-1.90%2B-orange?style=flat" alt="Rust 1.90 or newer">
  <img src="https://img.shields.io/badge/status-pre--release-yellow?style=flat" alt="Status pre-release">
</p>
<!-- Thêm huy hiệu lượt sao, lượt tải và cộng đồng sau khi phát hành. -->
<p align="center"><a href="README.md">English</a> · Tiếng Việt</p>
<p align="center">Trình soạn thảo viết bằng Rust, chạy trực tiếp trên macOS để phát triển dự án web dùng TypeScript và JavaScript.</p>
<p align="center">
  <a href="#tính-năng">Tính năng</a> ·
  <a href="#bắt-đầu">Bắt đầu</a> ·
  <a href="#tài-liệu">Tài liệu</a> ·
  <a href="#đóng-góp">Đóng góp</a> ·
  <a href="#giấy-phép">Giấy phép</a>
</p>

<!-- Hero screenshot: restore when docs/images/hero-*.png land.
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/hero-dark.png">
  <img src="docs/images/hero-light.png" alt="Giao diện Tempest với cây thư mục dự án, npm Scripts và Terminal được ghim quanh vùng soạn thảo TypeScript">
</picture>
-->

Mở một dự án web để sửa mã, tìm ký hiệu và xem lại thay đổi trong cùng một cửa sổ.
Bạn có thể chạy script của dự án, gỡ lỗi JavaScript và xem kết quả kiểm thử ngay trong giao diện làm việc.

<!-- Screenshots: restore when docs/images/*.png land.
<details>
<summary>Ảnh chụp màn hình khác</summary>

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/completion-dark.png">
        <img src="docs/images/completion-light.png" alt="Danh sách gợi ý mã TypeScript và chữ ký hàm trong trình soạn thảo">
      </picture><br>
      Gợi ý mã TypeScript và chữ ký hàm
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/debugger-dark.png">
        <img src="docs/images/debugger-light.png" alt="Trình gỡ lỗi đang dừng tại một điểm ngắt">
      </picture><br>
      Trình gỡ lỗi dừng tại điểm ngắt
    </td>
  </tr>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/tests-dark.png">
        <img src="docs/images/tests-light.png" alt="Tests window hiển thị cây kết quả kiểm thử">
      </picture><br>
      Kết quả kiểm thử trong giao diện làm việc
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/git-dark.png">
        <img src="docs/images/git-light.png" alt="Cửa sổ commit Git hiển thị các tệp đã thay đổi">
      </picture><br>
      Thay đổi trong Git và các thao tác commit
    </td>
  </tr>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/search-dark.png">
        <img src="docs/images/search-light.png" alt="Kết quả Search Everywhere hiển thị trên vùng soạn thảo">
      </picture><br>
      Search Everywhere
    </td>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/vue-dark.png">
        <img src="docs/images/vue-light.png" alt="Gợi ý mã trong một component Vue dạng tệp đơn">
      </picture><br>
      Gợi ý mã trong template Vue
    </td>
  </tr>
</table>

</details>
-->

## Tính năng

### Trình soạn thảo

- **Chỉnh sửa** với các tab, khung chia, nhiều con trỏ, vùng chọn hình chữ nhật và thao tác hoàn tác theo nhóm.
- **Hiển thị mã** với tính năng tự ngắt dòng khi hiển thị, thu gọn mã, đường chỉ dẫn thụt lề và ghim dòng khi cuộn.
- **Lưu tệp** bằng Save All, với lời nhắc khi có thay đổi chưa lưu và cơ chế xử lý xung đột với bản trên đĩa. Khi lưu, Tempest dùng kiểu xuống dòng LF hoặc CRLF xác định từ dấu xuống dòng đầu tiên của tệp; tệp lẫn hai kiểu sẽ được chuẩn hóa về một kiểu.
- **Tệp lớn** hơn 20.000.000 byte vẫn có thể chỉnh sửa ở chế độ riêng, tối đa 256.000.000 byte.

[Thiết lập trình soạn thảo](docs/settings.md) · [Thu gọn mã](docs/code-folding.md) · [Lưu tệp](docs/file-saving.md)

### Hỗ trợ ngôn ngữ

- **TypeScript, JavaScript, TSX và JSX** dùng máy chủ ngôn ngữ TypeScript để báo lỗi và cảnh báo, gợi ý mã, tự thêm import, hiển thị chữ ký hàm và điều hướng theo ký hiệu.
- **JSON, JSONC và JSON5** có chẩn đoán theo từng biến thể, cùng tính năng kiểm tra và gợi ý theo schema khi ngoại tuyến.
- **CSS, SCSS, Less và HTML** có tô màu cú pháp và hỗ trợ máy chủ riêng cho stylesheet và HTML. Tailwind CSS dùng máy chủ riêng để gợi ý tên lớp và hiển thị thông tin khi rê chuột.
- **Vue, Angular và Svelte** có các tính năng ngôn ngữ riêng cho từng framework. Cài công cụ phù hợp trong dự án và đánh dấu dự án là đáng tin cậy để bật các máy chủ này.

[Tính năng ngôn ngữ](docs/language-features.md) · [Thiết lập máy chủ ngôn ngữ cho framework](docs/language-features.md#framework-language-servers) · [JSON](docs/json.md)

### Điều hướng và tìm kiếm

- **Chuyển đến tệp và ký hiệu** bằng Go to File, Search Everywhere, File Structure và tính năng tìm ký hiệu trong không gian làm việc.
- **Di chuyển trong mã** bằng đường dẫn phân cấp, Navigation Bar, Back/Forward và cây phân cấp lời gọi.
- **Tìm và thay thế** trong vùng chọn, tệp hoặc cả dự án, có hỗ trợ biểu thức chính quy và xem trước thay đổi khi thay thế trên toàn dự án. Dùng Find Usages để xem các nơi tham chiếu.
- **Quay lại vị trí đang làm việc** nhờ Recent Locations, dấu trang có phím gợi nhớ và mô tả, cùng danh sách tổng hợp các chú thích TODO.

[Tìm và thay thế](docs/find-and-replace.md) · [Tìm trong dự án](docs/project-search.md) · [Dấu trang](docs/bookmarks.md) · [Danh sách TODO](docs/todo-index.md)

### Tái cấu trúc và sinh mã

- **Tái cấu trúc mã** bằng các thao tác đổi tên trên toàn dự án, tách mã, nội tuyến và các thao tác tái cấu trúc component React được hỗ trợ.
- **Xem lại thay đổi** trong bản so sánh trước khi áp dụng các chỉnh sửa nhiều tệp được hỗ trợ. Cập nhật các câu lệnh import khi di chuyển tệp trong dự án nếu máy chủ TypeScript đã sẵn sàng.
- **Sinh mã** cho hàm khởi tạo, phần triển khai interface và khung kiểm thử, đồng thời hỗ trợ mẫu hậu tố và Emmet.
- **Định dạng và lint** bằng Prettier, ESLint và Stylelint cài trong dự án, với các thao tác khi lưu có thể tùy chỉnh.

[Tái cấu trúc và thao tác theo ngữ cảnh](docs/language-features.md#refactoring-and-intentions) · [Sinh mã](docs/language-features.md#generate) · [Emmet](docs/emmet.md) · [Định dạng và lint](docs/format-and-lint.md)

### Chạy, gỡ lỗi, kiểm thử và độ phủ mã

- **Chạy script** và cấu hình đã lưu trong dự án đáng tin cậy. Kết quả đầu ra hiển thị ngay khi có và bạn có thể dừng hoặc chạy lại.
- **Gỡ lỗi JavaScript** bằng js-debug cho Node.js và những cách khởi chạy Chrome, Edge được hỗ trợ. Xem điểm ngắt, các khung trong ngăn xếp lời gọi, biến, biểu thức theo dõi và giá trị hiển thị ngay trong mã.
- **Chạy kiểm thử** từ lề trình soạn thảo trong các tệp kiểm thử mà Tempest nhận diện được, rồi xem kết quả và đầu ra, cũng như chạy lại kiểm thử trong cửa sổ Tests. Tempest hỗ trợ gỡ lỗi với Jest, Vitest, Mocha và Playwright; các lượt chạy Karma và Cypress chưa hỗ trợ gỡ lỗi.
- **Xem độ phủ mã** của Jest, Vitest và Mocha trong cửa sổ Coverage và ở lề trình soạn thảo.

[Chạy script](docs/run-scripts.md) · [Run Anything](docs/run-anything.md) · [Debugger](docs/debugger.md) · [Kiểm thử và độ phủ mã](docs/test-runner.md)

### Git

- **Xem lại thay đổi** qua các dấu chỉ báo ở lề trình soạn thảo, thao tác theo từng khối thay đổi và bản so sánh dạng gộp hoặc song song.
- **Chuẩn bị commit** bằng cách đưa tệp, khối thay đổi hoặc từng dòng vào vùng stage, rồi tạo hoặc sửa commit ngay trong giao diện làm việc.
- **Quản lý nhánh** bằng cách chuyển nhánh, tạo nhánh và giải quyết xung đột. Có thể hủy các thao tác Fetch, Pull, Push và Update Project.
- **Xem lịch sử** qua nhật ký commit, bản so sánh giữa các phiên bản, blame và stash. Khôi phục các chỉnh sửa bằng Local History.

[Quy trình làm việc với Git](docs/git-core.md) · [Local History](docs/local-history.md)

### Cửa sổ công cụ và giao diện làm việc

- **Sắp xếp cửa sổ công cụ** như Project, Problems, Terminal, npm Scripts và Services vào các vị trí ghim.
- **Tùy chỉnh không gian làm việc** với Squall Dark, Squall Light và chế độ hiển thị riêng cho từng dự án. Dùng Quick Switch để đổi giao diện hoặc mở sơ đồ phím tắt để chỉnh sửa.
- **Làm việc theo ngữ cảnh** với tệp nháp và số lượt sử dụng, số phần triển khai do Code Vision hiển thị khi có hỗ trợ.

[Giao diện làm việc và thiết lập](docs/settings.md) · [Code Vision](docs/language-features.md#code-vision)

### Chế độ Power Save

- **Bật hoặc tắt theo từng dự án** qua menu File, Command Palette hoặc thanh trạng thái.
- **Tạm dừng tác vụ nền** như gợi ý mã tự động, gợi ý nội tuyến và tô sáng các chỗ sử dụng ký hiệu. Cây cấu trúc mã vẫn cập nhật khi lưu.
- **Tiếp tục dùng các thao tác thủ công** như gọi gợi ý mã và Go to Definition. Máy chủ TypeScript vẫn phân tích các chỉnh sửa.

[Power Save Mode](docs/language-features.md#power-save-mode)

### Gõ tiếng Việt và Telex

- **Gõ trực tiếp trong trình soạn thảo** qua cơ chế nhập liệu (input method) của macOS, có hỗ trợ cập nhật và chốt văn bản đang soạn.
- **Dùng các ô nhập hỗ trợ bộ gõ** như Quick Switch, ô tìm kiếm trong Tests và Debug console. Các bài kiểm tra mô phỏng văn bản đang gõ cũng bao gồm hộp gợi ý mã.
- **Kiểm tra khả năng nhập liệu** bằng kiểm thử đơn vị và các tình huống mô phỏng văn bản đang gõ. Việc kiểm tra thao tác gõ bằng bàn phím thật và cửa sổ chọn gợi ý với Telex và Gõ Nhanh vẫn đang chờ thực hiện.

[Quick Switch](docs/settings.md#quick-switch) · [Tests](docs/test-runner.md) · [Debug console](docs/debugger.md) · [Kiểm tra giao diện](docs/visual-review.md)

## Bắt đầu

**Yêu cầu.** Cần macOS với Xcode và bộ công cụ Metal đi kèm, Rust từ 1.90 và Python từ 3.10 để chạy script. Máy chủ TypeScript và các dự án mẫu dùng để kiểm thử cần npm và Node.js từ 22.22.2 trong nhánh 22.x, hoặc từ 24 trở lên. Quy trình phát triển đã được kiểm chứng trên Apple silicon. Chưa kiểm chứng trên máy Mac dùng Intel.

**Biên dịch và chạy** từ thư mục gốc của kho mã.

```sh
fixtures/ts-sample/prepare.sh
cargo build --release -p tempest
target/release/tempest fixtures/ts-sample
```

**Đóng gói Tempest.app** bằng `scripts/bundle-app.sh`. Gói ứng dụng mặc định nằm tại `target/release/bundle/Tempest.app`.

**Lần chạy đầu tiên.** Chọn **Trust** cho dự án mẫu rồi mở `src/session/store.ts`. Kiểm tra xem dòng 22 có gạch chân đỏ và thanh trạng thái có hiển thị **TypeScript 5.9.3** cùng chấm báo sẵn sàng hay không.

Xem [Bắt đầu](docs/getting-started.md) để biết lệnh chạy ứng dụng đã đóng gói, các công cụ cần dùng trong dự án và cách khắc phục sự cố.

## Tài liệu

| Chủ đề | Hướng dẫn | Nội dung |
| --- | --- | --- |
| Chỉnh sửa | [Thu gọn mã](docs/code-folding.md) | Thao tác thu gọn, phím tắt và cách hoạt động khi chỉnh sửa |
| Chỉnh sửa | [Lưu tệp](docs/file-saving.md) | Xung đột với bản trên đĩa, mã hóa ký tự và kiểu xuống dòng |
| Chỉnh sửa | [Tìm và thay thế](docs/find-and-replace.md) | Search Everywhere, tìm trong tệp, tìm chỗ sử dụng và thay thế |
| Chỉnh sửa | [Tìm trong dự án](docs/project-search.md) | Tìm văn bản trong toàn dự án và xem trước thay đổi khi thay thế |
| Chỉnh sửa | [Dấu trang](docs/bookmarks.md) | Danh sách có tên, phím gợi nhớ và bộ dấu trang theo nhánh |
| Chỉnh sửa | [Danh sách TODO](docs/todo-index.md) | Ký hiệu trong chú thích và cửa sổ công cụ TODO |
| Ngôn ngữ và framework | [Tính năng ngôn ngữ](docs/language-features.md) | Máy chủ ngôn ngữ, điều hướng, tái cấu trúc và Power Save |
| Ngôn ngữ và framework | [JSON](docs/json.md) | Các biến thể, cách tìm schema và chẩn đoán |
| Ngôn ngữ và framework | [Emmet](docs/emmet.md) | Mở rộng cú pháp viết tắt trong HTML, JSX và CSS |
| Ngôn ngữ và framework | [Ánh xạ framework](docs/framework-mapping.md) | Nhận diện framework và quy tắc theo thư mục |
| Ngôn ngữ và framework | [Phân giải bí danh](docs/alias-resolution.md) | Bí danh import trong TypeScript và công cụ đóng gói |
| Ngôn ngữ và framework | [Định dạng và lint](docs/format-and-lint.md) | Công cụ của dự án, quy tắc trình bày mã và thao tác khi lưu |
| Chạy, gỡ lỗi và kiểm thử | [Chạy script](docs/run-scripts.md) | Script npm, cấu hình chạy và điều khiển tiến trình |
| Chạy, gỡ lỗi và kiểm thử | [Run Anything](docs/run-anything.md) | Lệnh, gợi ý và lịch sử |
| Chạy, gỡ lỗi và kiểm thử | [Debugger](docs/debugger.md) | Thiết lập js-debug, đặt điểm ngắt và kiểm tra trạng thái chương trình |
| Chạy, gỡ lỗi và kiểm thử | [Trình chạy kiểm thử](docs/test-runner.md) | Thiết lập trình chạy, kết quả kiểm thử và độ phủ mã |
| Git và lịch sử | [Git](docs/git-core.md) | Bản so sánh, commit, thao tác với nhánh và lịch sử |
| Git và lịch sử | [Local History](docs/local-history.md) | Lưu giữ, so sánh và khôi phục các phiên bản |
| Cấu hình | [Bắt đầu](docs/getting-started.md) | Biên dịch từ mã nguồn, đóng gói và thiết lập máy chủ ngôn ngữ |
| Cấu hình | [Thiết lập và phím tắt](docs/settings.md) | EditorConfig, sơ đồ phím tắt và thiết lập giao diện làm việc |
| Cấu hình | [File Watchers](docs/file-watchers.md) | Quy tắc, trạng thái tin cậy của dự án và đầu ra của công cụ |
| Cấu hình | [Gợi ý phiên bản npm](docs/npm-version-hints.md) | Siêu dữ liệu của gói phụ thuộc, bộ nhớ đệm và việc xin phép truy cập registry |
| Cấu hình | [Kiểm tra gói phụ thuộc](docs/dependency-audit.md) | Chủ động kiểm tra các gói, xem kết quả và khắc phục vấn đề |
| Thư viện backend | [Tiến trình và PTY](docs/process-and-pty.md) | Chạy tiến trình, nhập xuất trong terminal và hủy tiến trình |
| Thư viện backend | [CSS Modules](docs/css-modules.md) | Gợi ý tên lớp và tìm định nghĩa |
| Thư viện backend | [Phiên bản ngôn ngữ JavaScript](docs/language-level.md) | Giá trị mặc định của dự án và thiết lập ghi đè theo thư mục |
| Thư viện backend | [Công cụ cơ sở dữ liệu](docs/database-tools.md) | Trình điều khiển, truy vấn và chuyển dữ liệu |
| Thư viện backend | [HTTP client](docs/http-client.md) | Tệp yêu cầu, môi trường và cơ chế truyền tải |
| Thư viện backend | [Docker](docs/docker.md) | Kết nối với Docker Engine và thao tác với tài nguyên |
| Thư viện backend | [Plugin](docs/plugins.md) | Manifest, quyền của plugin và giám sát tiến trình |
| Thư viện backend | [Trình thông dịch từ xa](docs/remote-interpreters.md) | Chạy Node qua Docker hoặc SSH |
| Thư viện backend | [Máy chủ xem trước](docs/preview-server.md) | Phục vụ tệp cục bộ và tự tải lại khi có thay đổi |
| Thư viện backend | [Tạo khung dự án](docs/project-scaffold.md) | Mẫu npm và cách tạo dự án |

| Ghi chép của nhóm bảo trì |
| --- |
| [Đo hiệu năng](docs/performance-measurement.md) |
| [Kiểm tra giao diện](docs/visual-review.md) |
| [Yêu cầu đối với bộ công cụ](docs/toolchain-prerequisites.md) |
| [Giấy phép GPUI](docs/gpui-license-probe.md) |
| [Giấy phép lớp nền tảng GPUI](docs/gpui-platform-license-probe.md) |
| [Menu gốc của hệ điều hành](docs/gpui-native-menu-probe.md) |
| [Khảo sát lớp nền tảng GPUI](docs/gpui-spike-probes.md) |
| [Schema giao diện](docs/theme-schema-boundary-probe.md) |

## Tình trạng dự án

Tempest 0.1.0 là bản tiền phát hành chỉ dành cho macOS. Bạn cần biên dịch từ mã nguồn. Chưa có bản phát hành nhị phân dựng sẵn.

CSS Modules, thiết lập phiên bản ngôn ngữ JavaScript, công cụ cơ sở dữ liệu, HTTP client, Docker, plugin, trình thông dịch từ xa, máy chủ xem trước và tính năng tạo khung dự án hiện là các thư viện backend, chưa có giao diện desktop.

Các hạng mục được ghi lại để làm tiếp gồm đổi tên và kiểm tra biểu mẫu trong template Angular, cùng tái cấu trúc và định dạng mã Svelte. [Phạm vi hỗ trợ Angular](docs/language-features.md#angular) · [Phạm vi hỗ trợ Svelte](docs/language-features.md#svelte)

## Đóng góp

Xem [CONTRIBUTING.md](CONTRIBUTING.md) để biết lệnh biên dịch và kiểm thử, cách kiểm tra ảnh chụp màn hình, xử lý nhập liệu và chính sách clean-room.
Xem [AGENTS.md](AGENTS.md) để biết quy tắc của kho mã và quy trình làm việc của agent.

## Giấy phép

Tempest được cấp phép theo [MIT License](LICENSE-MIT) hoặc [Apache License, Version 2.0](LICENSE-APACHE), tùy bạn chọn.
[Thông báo về bên thứ ba](THIRD-PARTY-NOTICES.md) ghi lại giấy phép của các thành phần phụ thuộc và tài nguyên đi kèm.

Trừ khi bạn nêu rõ điều khác, mọi đóng góp mà bạn chủ ý gửi để đưa vào Tempest, theo định nghĩa trong giấy phép Apache-2.0, sẽ được cấp phép theo cả hai giấy phép nêu trên mà không kèm bất kỳ điều khoản hay điều kiện bổ sung nào.

## Lời cảm ơn

- **GPUI** (`gpui-pre` và `gpui-pre-platform`), **gpui-component** và **alacritty_terminal** dùng giấy phép Apache-2.0.
- **Tree-sitter** (kể cả các bộ ngữ pháp đi kèm) và **Tokio** dùng giấy phép MIT. Tempest phụ thuộc trực tiếp vào **Ropey** 1.x (MIT).
- **IBM Plex Mono** dùng giấy phép SIL OFL-1.1. Các biểu tượng **Lucide** đi kèm có thông báo giấy phép ISC và MIT.

[Thông báo về bên thứ ba](THIRD-PARTY-NOTICES.md) · [Tài nguyên đi kèm](crates/tempest-ui/assets/README.md)
