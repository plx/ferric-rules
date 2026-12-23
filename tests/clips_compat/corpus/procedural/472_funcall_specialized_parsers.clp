; `funcall` refuses a function CLIPS parses specially: it prints a recoverable
; notice, returns FALSE without evaluating the operands, and leaves control flow
; and bindings alone.
(deftemplate item (slot n (default-dynamic (funcall return 7))))
(deffacts seed (n 1))
(deffunction after-return () (funcall return 7) (printout t "after return" crlf) done)
(deffunction after-eval-return () (eval "(funcall return 7)") (printout t "after eval" crlf) done)
(deffunction loops ()
  (loop-for-count (?i 1 2) do (funcall break) (printout t "loop " ?i crlf))
  (progn$ (?x (create$ a b)) (eval "(funcall break)") (printout t "field " ?x crlf))
  done)
(deffunction binds (?x) (funcall bind ?x 9) ?x)
(deffunction operand () (printout t "never evaluated" crlf) 1)
(defrule control
  (declare (salience 10))
  =>
  (printout t (after-return) crlf)
  (printout t (after-eval-return) crlf)
  (printout t (loops) crlf)
  (printout t (binds 3) crlf)
  (funcall return)
  (printout t "rule continues" crlf))
(defrule names
  (n 1)
  =>
  (progn$ (?name (create$ assert modify duplicate bind if while loop-for-count progn progn$ foreach
                          switch return break any-factp find-fact find-all-facts do-for-fact
                          do-for-all-facts delayed-do-for-all-facts "return"))
    (printout t ?name " " (funcall ?name (operand)) crlf)))
(defrule default
  (declare (salience -10))
  =>
  (assert (item))
  (do-for-fact ((?i item)) TRUE (printout t "default " ?i:n crlf)))
