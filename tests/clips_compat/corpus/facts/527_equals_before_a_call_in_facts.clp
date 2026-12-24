; `=(call)` is the same field as `(call)`, in every asserted fact and slot.
(deftemplate item (slot n) (multislot tags))

(deffunction add-item (?n)
  (assert (item (n =(* ?n 10)) (tags =(create$ from function)))))

(defgeneric describe)
(defmethod describe ((?n INTEGER))
  (assert (described =(+ ?n 1))))

(deffacts seed
  (go 4)
  (plain =(+ 1 2) = (* 2 3) x =(create$ a b))
  (plain =(if (> 1 0) then yes else no))
  (item (n =(+ 1 0)) (tags = (create$ 1 2) 3 =(+ 3 1))))

(defrule in-actions
  (declare (salience 10))
  (go ?x)
  =>
  (assert (action =(+ ?x 1) ?x) (item (n = (+ ?x 2)) (tags =(sym-cat t ?x))))
  (add-item ?x)
  (describe ?x)
  (assert-string "(parsed =(+ 100 1) b)")
  (assert-string "(item (n =(+ 100 2)))")
  (eval "(assert (item (n =(+ 200 3))))"))

(defrule replace
  (declare (salience 9))
  ?f <- (item (n 1))
  =>
  (duplicate ?f (n =(+ 1 6)) (tags = (create$ copy)))
  (modify ?f (n =(+ 1 7))))

(defrule show-item
  (declare (salience -1))
  (item (n ?n) (tags $?tags))
  =>
  (printout t "item " ?n " " ?tags crlf))

(defrule show-ordered
  (declare (salience -2))
  (or (plain $?fields) (action $?fields) (described $?fields) (parsed $?fields))
  =>
  (printout t ?fields crlf))
