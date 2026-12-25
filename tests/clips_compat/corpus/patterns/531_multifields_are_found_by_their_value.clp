; A multifield that is compared with all fields of a list, or all but a fixed number, is
; equal to no list that only begins or ends like it, or that has other types of values.
(deftemplate s (multislot v))
(deffacts lists
  (b 1 2 3 4 5 6 7 8 9) (b 1 2 3 4 5 6 7 8 9 10) (b 0 1 2 3 4 5 6 7 8 9)
  (b 1 2 3 4 5 6 7 8 9.0) (b 1 2 3 4 5 6 7 8 "9") (b 9) (b)
  (s (v 1 2 3 4 5 6 7 8 9)) (s (v 0 1 2 3 4 5 6 7 8 9 10)) (s (v 1 2 3 4 5 6 7 8))
  (s (v 0 1 2 3 4 5 6 7 8 9)) (s (v 7 8 9)) (s (v 9)) (s (v 0 9 0)) (s (v 0 0)) (s)
  (s (v 1 2 3 4 5 6 7 8 9.0)) (s (v a)) (s (v b)) (s (v c)) (s (v d)) (s (v e)))
; Few enough facts are looked through without an index.
(deffacts more
  (b a) (b b) (b c) (b d) (b e) (b f) (b g) (b h) (b i) (b j) (b k) (b l)
  (s (v f)) (s (v g)) (s (v h)) (s (v i)) (s (v j)) (s (v k)))
(defrule whole
  (a $?x) (not (b $?x)) => (printout t "whole " $?x crlf))
(defrule rest
  (a $?x) (exists (b ? $?x)) => (printout t "rest " $?x crlf))
(defrule middle
  (a $?x) (not (s (v ? $?x ?))) => (printout t "middle " $?x crlf))
(defrule slot
  (a $?x) (exists (s (v $?x))) => (printout t "slot " $?x crlf))
(defrule join
  (a $?x) (s (v $?x)) => (printout t "join " $?x crlf))
