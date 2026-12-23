i=0
sum=0
while [ $i -lt 300000 ]; do
    sum=$((sum + i))
    i=$((i + 1))
done
echo $sum
