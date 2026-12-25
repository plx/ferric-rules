; The match of a group goes with the last pattern that has matched the fact. That can be
; one which only supports an `exists` in the group, or one of a group in the group.
(defrule one (exists (and (not (b ?)) (exists (a ?)))) => (printout t "one" crlf))
(defrule two (not (and (c ?y) (b ?y) (exists (b ?x)))) => (printout t "two" crlf))
(defrule three (not (and (d ?) (exists (and (exists (e ?)) (d ?))))) => (printout t "three" crlf))
(defrule four (not (and (exists (d ?)) (exists (and (d ?) (e ?))))) => (printout t "four" crlf))
(defrule five (go) (not (and (exists (and (g ?) (h ?))) (g ?))) => (printout t "five" crlf))
(defrule six (go) (not (and (g ?) (exists (and (i ?))) (not (and (not (g ?)))))) => (printout t "six" crlf))
(defrule seven (go) (not (and (exists (j ?)) (l ?) (not (and (not (l ?)))))) => (printout t "seven" crlf))
(defrule eight (go) (not (and (exists (j ?)) (l ?) (exists (and (not (j ?)))))) => (printout t "eight" crlf))
(deffacts d (b 1) (c 1) (a 2) (d 1) (e 2) (go) (h 1) (g 1) (g 2) (i 2) (j 1) (l 1) (l 2))
