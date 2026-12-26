;; As in 484_gap_leading_test_in_group, CLIPS does not see at a reset that a group holds
;; that starts with a true test, also if it starts another group. There is no (q), so all
;; of these conditions are true.
(deffacts d (p))
(defrule r (declare (salience 4)) (exists (exists (test (> 2 1)) (not (q))) (p)) => (printout t "r" crlf))
(defrule s (declare (salience 3)) (not (and (not (and (test (> 2 1)) (not (q)))) (p))) => (printout t "s" crlf))
(defrule t (declare (salience 2)) (exists (test (> 2 1)) (exists (test (> 2 1)) (not (q))) (p)) => (printout t "t" crlf))
(defrule u (declare (salience 1)) (exists (test (> 2 1)) (not (q))) (p) => (printout t "u" crlf))
