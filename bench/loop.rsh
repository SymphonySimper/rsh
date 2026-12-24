fn main() {
    let mut i = 0;
    let mut sum = 0;
    while i < 300000 {
        sum = sum + i;
        i = i + 1;
    }
    print(sum);
}
