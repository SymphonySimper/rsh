# Returns through a variable, as `$(fib ...)` would start a process each time.
fib() {
    if [ $1 -lt 2 ]; then
        r=$1
    else
        fib $(($1 - 1))
        set -- $1 $r
        fib $(($1 - 2))
        r=$(($2 + r))
    fi
}
fib 20
echo $r
