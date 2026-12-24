; An empty focus stack makes the run focus on MAIN again. A return within a
; function that the rule calls does not touch the focus, while one with a failing
; value does.
(deffunction f () (return 3))
(defrule a (declare (salience 5)) => (printout t "a" crlf) (return))
(defrule b (declare (salience 4)) => (printout t "b" (f) (get-focus-stack) crlf) (return 3))
(defrule c (declare (salience 3)) =>
  (progn$ (?x (create$ 1 2)) (printout t "c" ?x crlf) (if TRUE then (return ?x)))
  (printout t "never" crlf))
(defrule d => (printout t "d " (get-focus-stack) crlf))
