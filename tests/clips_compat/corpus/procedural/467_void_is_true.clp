; Only the symbol FALSE is a false condition. The result of a function that
; returns no value is true, in every form that tests one.
(deffunction silent () (printout t ""))
(defgeneric choose)
(defmethod choose ((?x INTEGER (silent))) (printout t "query method" crlf))
(defmethod choose ((?x INTEGER)) (printout t "plain method" crlf))
(deffacts d (a 1) (a 2))
(defrule test-ce (declare (salience 5)) (a 1) (test (silent)) => (printout t "test" crlf))
(defrule predicate (declare (salience 4)) (a ?x&:(silent)) => (printout t "predicate " ?x crlf))
(defrule negated (declare (salience 3)) (not (and (a ?) (test (silent)))) => (printout t "unexpected" crlf))
(defrule actions (a 1) =>
  (if (silent) then (printout t "if" crlf) else (printout t "unexpected else" crlf))
  (if (undefrule test-ce) then (printout t "undefrule" crlf))
  (while (silent) do (printout t "while" crlf) (break))
  (printout t (not (silent)) " " (and (silent) (silent)) " " (or (silent) FALSE) crlf)
  (printout t (length$ (find-all-facts ((?f a)) (silent))) crlf)
  (choose 1))
