on run
    set helper to POSIX path of (path to resource "quit-cn-ssd.command")
    do shell script "/usr/bin/open -b com.apple.Terminal " & quoted form of helper
end run
