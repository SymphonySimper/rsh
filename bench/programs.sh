# `env true`, because `true` is built into the shell itself.
true=$(command -v env)
true=${true%/env}/true
i=0
while [ $i -lt 200 ]; do
    $true
    i=$((i + 1))
done
