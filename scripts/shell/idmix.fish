function idmix --description 'Start OMP in the idmix project'
    # No arguments: ask for the usual catch-up summary. With arguments: send them as the first message instead.
    # Cheap start: AGENTS.md (already loaded) holds the current State; docs/ROADMAP.md and PRODUCT.md are read only when a task needs them.
    # Two machines (Linux desktop + Mac): fetch what the other one pushed, so both start from the same notes and code.
    git -C ~/builds/idmix pull --ff-only --quiet; or echo "idmix: git pull failed (unpushed or uncommitted work?); starting anyway" >&2
    if test (count $argv) -eq 0
        omp --cwd ~/builds/idmix "Using the State paragraph in AGENTS.md (already loaded) and the Next session list in docs/ROADMAP.md, give me a short summary of where we are before doing anything. Read PRODUCT.md or docs/PROTOCOL.md only for parts a task needs."
    else
        omp --cwd ~/builds/idmix $argv
    end
end
