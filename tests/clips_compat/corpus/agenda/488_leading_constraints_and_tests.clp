; Leading negations count as one condition when their constraints are the same,
; and as different ones when a test in them differs.
(deffunction above (?x ?limit) (> ?x ?limit))
(defrule even (not (item ?x&:(evenp ?x))) => (printout t "even" crlf))
(defrule absent-z (not (z)) => (printout t "absent z" crlf))
(defrule even-again (not (item ?y&:(evenp ?y))) => (printout t "even again" crlf))
(defrule above-1 (not (and (item ?x) (test (above ?x 1)))) => (printout t "above 1" crlf))
(defrule absent-y (not (y)) => (printout t "absent y" crlf))
(defrule above-2 (not (and (item ?x) (test (above ?x 2)))) => (printout t "above 2" crlf))
(defrule compared (not (and (item ?x) (test (> ?x 2)))) => (printout t "compared" crlf))
