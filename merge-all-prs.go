// merge-all-prs.go — Auto-merge SEMUA Pull Request terbuka di SEMUA repo milikmu.
//
// Cara pakai:
//   go run merge-all-prs.go                 # merge semua PR di semua repo kamu
//   go run merge-all-prs.go --dry-run       # lihat dulu apa yang akan di-merge (tanpa merge)
//   go run merge-all-prs.go --repo zomop/as # hanya repo tertentu
//   go run merge-all-prs.go --method squash # pakai squash merge (default: merge)
//   go run merge-all-prs.go --method rebase # pakai rebase merge
//   go run merge-all-prs.go --include-drafts # ikut merge PR draft juga
//   go run merge-all-prs.go --keep-branch    # jangan hapus branch setelah merge
//   go run merge-all-prs.go --admin          # paksa merge walau requirement belum terpenuhi
//
// Syarat:
//   1. Go terinstall (go version)
//   2. GitHub CLI terinstall & sudah login:  gh auth login
//      (atau set env GH_TOKEN / GITHUB_TOKEN)
//
// Yang dilakukan script ini:
//   1. Ambil daftar semua repo milik user yang login di gh (gh repo list).
//   2. Untuk tiap repo, ambil semua PR terbuka (gh pr list --state open).
//   3. Merge tiap PR sesuai --method, lalu hapus branch-nya (kecuali --keep-branch).
//      Kalau branch tidak bisa dihapus (mis. PR dari fork), merge tetap dianggap berhasil.
//   4. PR draft & PR yang konflik (CONFLICTING) dilewati secara default.
//   5. Kalau satu PR gagal di-merge, script lanjut ke PR berikutnya (tidak berhenti).
//   6. Di akhir tampil ringkasan: berapa repo, berapa PR, berapa berhasil/gagal/dilewati.
//
// Catatan keamanan:
//   - Jalankan dulu dengan --dry-run untuk melihat daftarnya.
//   - Merge bersifat permanen di GitHub. Pastikan kamu memang mau merge semua PR.
//   - Script ini hanya butuh Go stdlib + gh CLI, tanpa dependency tambahan.
package main

import (
	"bytes"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"os/exec"
	"strings"
)

// Repo merepresentasikan satu repository GitHub (hanya field yang dibutuhkan).
type Repo struct {
	NameWithOwner string `json:"nameWithOwner"`
}

// PR merepresentasikan satu Pull Request terbuka.
type PR struct {
	Number           int    `json:"number"`
	Title            string `json:"title"`
	HeadRefName      string `json:"headRefName"`
	IsDraft          bool   `json:"isDraft"`
	Mergeable        string `json:"mergeable"`        // MERGEABLE | CONFLICTING | UNKNOWN
	MergeStateStatus string `json:"mergeStateStatus"` // CLEAN | BLOCKED | DIRTY | ...
}

// Config menampung semua flag CLI.
type Config struct {
	Owner         string
	Repo          string
	Method        string
	DryRun        bool
	IncludeDrafts bool
	Admin         bool
	KeepBranch    bool
	Limit         int
	Verbose       bool
}

// Summary untuk laporan akhir.
type Summary struct {
	ReposTotal   int
	PRsTotal     int
	Merged       int
	Failed       int
	Skipped      int
	DryRunCount  int
}

func main() {
	cfg := parseFlags()

	// Validasi method merge.
	switch cfg.Method {
	case "merge", "squash", "rebase":
		// ok
	default:
		fmt.Fprintf(os.Stderr, "ERROR: --method harus salah satu dari: merge, squash, rebase (dapat: %q)\n", cfg.Method)
		os.Exit(2)
	}

	// Pastikan gh tersedia.
	if _, err := exec.LookPath("gh"); err != nil {
		fmt.Fprintln(os.Stderr, "ERROR: perintah 'gh' tidak ditemukan. Install GitHub CLI lalu jalankan: gh auth login")
		os.Exit(2)
	}

	// Tentukan owner: kalau tidak diisi, ambil dari gh api user.
	owner := cfg.Owner
	if owner == "" {
		login, err := getCurrentUser()
		if err != nil {
			fmt.Fprintf(os.Stderr, "ERROR: gagal mendapatkan user GitHub saat ini: %v\n", err)
			fmt.Fprintln(os.Stderr, "Pastikan sudah login: gh auth login")
			os.Exit(2)
		}
		owner = login
	}

	fmt.Printf("=== Auto-Merge Semua PR ===\n")
	fmt.Printf("Owner     : %s\n", owner)
	fmt.Printf("Method    : %s\n", cfg.Method)
	fmt.Printf("Dry-run   : %v\n", cfg.DryRun)
	if cfg.Repo != "" {
		fmt.Printf("Filter    : hanya repo %s\n", cfg.Repo)
	}
	fmt.Println()

	// Ambil daftar repo.
	repos, err := listRepos(owner, cfg)
	if err != nil {
		fmt.Fprintf(os.Stderr, "ERROR: gagal mengambil daftar repo: %v\n", err)
		os.Exit(1)
	}
	if len(repos) == 0 {
		fmt.Println("Tidak ada repo ditemukan.")
		return
	}
	fmt.Printf("Ditemukan %d repo. Memproses...\n\n", len(repos))

	sum := Summary{ReposTotal: len(repos)}

	// Proses tiap repo.
	for _, repo := range repos {
		prs, err := listOpenPRs(repo, cfg)
		if err != nil {
			fmt.Printf("[WARN] %s: gagal mengambil daftar PR: %v\n", repo, err)
			continue
		}
		if len(prs) == 0 {
			if cfg.Verbose {
				fmt.Printf("[INFO] %s: tidak ada PR terbuka.\n", repo)
			}
			continue
		}

		fmt.Printf("--- %s: %d PR terbuka ---\n", repo, len(prs))
		for _, pr := range prs {
			sum.PRsTotal++
			label := fmt.Sprintf("#%d %q (%s -> ...)", pr.Number, pr.Title, pr.HeadRefName)

			// Lewati draft kecuali diminta.
			if pr.IsDraft && !cfg.IncludeDrafts {
				fmt.Printf("  [SKIP] %s — PR draft (pakai --include-drafts untuk ikut merge)\n", label)
				sum.Skipped++
				continue
			}

			// Lewati yang konflik.
			if strings.EqualFold(pr.Mergeable, "CONFLICTING") {
				fmt.Printf("  [SKIP] %s — konflik, perlu diselesaikan manual\n", label)
				sum.Skipped++
				continue
			}

			if cfg.DryRun {
				fmt.Printf("  [DRY-RUN] %s — akan di-merge dengan method %q\n", label, cfg.Method)
				sum.DryRunCount++
				continue
			}

			if err := mergePR(repo, pr.Number, cfg); err != nil {
				fmt.Printf("  [FAIL] %s — %v\n", label, err)
				sum.Failed++
				continue
			}
			fmt.Printf("  [OK] %s — berhasil di-merge (%s)\n", label, cfg.Method)
			sum.Merged++

			// Hapus branch setelah merge. Kalau gagal (mis. PR dari fork atau
			// branch sudah dihapus), tampilkan peringatan saja — merge tetap sukses.
			if !cfg.KeepBranch && pr.HeadRefName != "" {
				if err := deleteBranch(repo, pr.HeadRefName); err != nil {
					fmt.Printf("  [WARN] branch %s tidak dihapus: %v\n", pr.HeadRefName, err)
				} else {
					fmt.Printf("  [OK] branch %s dihapus\n", pr.HeadRefName)
				}
			}
		}
		fmt.Println()
	}

	// Ringkasan akhir.
	fmt.Println("=== Ringkasan ===")
	fmt.Printf("Repo diproses : %d\n", sum.ReposTotal)
	fmt.Printf("PR ditemukan  : %d\n", sum.PRsTotal)
	fmt.Printf("Berhasil merge: %d\n", sum.Merged)
	fmt.Printf("Gagal merge   : %d\n", sum.Failed)
	fmt.Printf("Dilewati      : %d\n", sum.Skipped)
	if cfg.DryRun {
		fmt.Printf("Akan di-merge : %d (dry-run, tidak ada yang benar-benar di-merge)\n", sum.DryRunCount)
	}

	// Exit code: 1 kalau ada yang gagal, 0 kalau semua lancar.
	if sum.Failed > 0 {
		os.Exit(1)
	}
}

func parseFlags() Config {
	var cfg Config
	flag.StringVar(&cfg.Owner, "owner", "", "Owner GitHub (default: user yang login di gh)")
	flag.StringVar(&cfg.Repo, "repo", "", "Hanya proses repo ini, format OWNER/REPO (mis. zomop/as)")
	flag.StringVar(&cfg.Method, "method", "merge", "Metode merge: merge | squash | rebase")
	flag.BoolVar(&cfg.DryRun, "dry-run", false, "Tampilkan apa yang akan di-merge tanpa benar-benar merge")
	flag.BoolVar(&cfg.IncludeDrafts, "include-drafts", false, "Ikut merge PR draft")
	flag.BoolVar(&cfg.Admin, "admin", false, "Paksa merge walau requirement (checks/review) belum terpenuhi")
	flag.BoolVar(&cfg.KeepBranch, "keep-branch", false, "Jangan hapus branch setelah merge")
	flag.IntVar(&cfg.Limit, "limit", 1000, "Maksimal repo/PR yang diambil per query")
	flag.BoolVar(&cfg.Verbose, "verbose", false, "Tampilkan info tambahan (mis. repo tanpa PR)")
	flag.Parse()
	return cfg
}

// runGH menjalankan perintah gh dan mengembalikan stdout-nya.
// Stderr digabung ke error agar mudah ditampilkan ke user.
func runGH(args ...string) (string, error) {
	cmd := exec.Command("gh", args...)
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		msg := strings.TrimSpace(stderr.String())
		if msg == "" {
			msg = strings.TrimSpace(stdout.String())
		}
		if msg == "" {
			msg = err.Error()
		}
		return "", fmt.Errorf("gh %s: %s", strings.Join(args, " "), msg)
	}
	return stdout.String(), nil
}

// getCurrentUser mengambil login user yang sedang login di gh.
func getCurrentUser() (string, error) {
	out, err := runGH("api", "user", "--jq", ".login")
	if err != nil {
		return "", err
	}
	return strings.TrimSpace(out), nil
}

// listRepos mengambil semua repo milik owner.
// Kalau --repo diisi, hanya repo itu yang dikembalikan.
func listRepos(owner string, cfg Config) ([]string, error) {
	if cfg.Repo != "" {
		return []string{cfg.Repo}, nil
	}
	// Catatan: owner adalah argumen posisi di "gh repo list", bukan flag --owner.
	out, err := runGH(
		"repo", "list", owner,
		"--limit", fmt.Sprintf("%d", cfg.Limit),
		"--json", "nameWithOwner",
	)
	if err != nil {
		return nil, err
	}
	var repos []Repo
	if err := json.Unmarshal([]byte(out), &repos); err != nil {
		return nil, fmt.Errorf("parse JSON repo list: %w", err)
	}
	names := make([]string, 0, len(repos))
	for _, r := range repos {
		if r.NameWithOwner != "" {
			names = append(names, r.NameWithOwner)
		}
	}
	return names, nil
}

// listOpenPRs mengambil semua PR terbuka di satu repo.
func listOpenPRs(repo string, cfg Config) ([]PR, error) {
	out, err := runGH(
		"pr", "list",
		"--repo", repo,
		"--state", "open",
		"--limit", fmt.Sprintf("%d", cfg.Limit),
		"--json", "number,title,headRefName,isDraft,mergeable,mergeStateStatus",
	)
	if err != nil {
		return nil, err
	}
	var prs []PR
	if err := json.Unmarshal([]byte(out), &prs); err != nil {
		return nil, fmt.Errorf("parse JSON PR list: %w", err)
	}
	return prs, nil
}

// mergePR me-merge satu PR dengan method yang dipilih.
// Penghapusan branch dilakukan terpisah (deleteBranch) supaya kegagalan
// menghapus branch tidak dianggap sebagai kegagalan merge.
func mergePR(repo string, number int, cfg Config) error {
	args := []string{
		"pr", "merge", fmt.Sprintf("%d", number),
		"--repo", repo,
	}
	switch cfg.Method {
	case "squash":
		args = append(args, "--squash")
	case "rebase":
		args = append(args, "--rebase")
	default: // merge
		args = append(args, "--merge")
	}
	if cfg.Admin {
		args = append(args, "--admin")
	}
	_, err := runGH(args...)
	return err
}

// deleteBranch menghapus branch head di repo setelah PR di-merge.
// Memakai GitHub API langsung (bukan --delete-branch) supaya tidak ikut
// mengubah branch lokal dan tidak membuat merge "gagal" kalau branch memang
// tidak bisa dihapus (mis. PR dari fork).
func deleteBranch(repo, branch string) error {
	_, err := runGH(
		"api", "-X", "DELETE",
		fmt.Sprintf("repos/%s/git/refs/heads/%s", repo, branch),
	)
	return err
}
