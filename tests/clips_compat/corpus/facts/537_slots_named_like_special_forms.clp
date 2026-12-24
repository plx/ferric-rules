; In a fact of a deftemplate, these lists are slots.
(deftemplate rule
  (multislot if) (multislot then) (slot while (default 0)) (slot switch) (slot assert) (slot bind)
  (multislot progn$) (multislot do-for-fact))
(deftemplate holder (slot fact))
(deffacts start (rule (if x is y) (then a is b)))
(deffunction add (?x) (assert (rule (if ?x then (+ 1 2)) (switch on))))
(defrule first
  (declare (salience 1))
  ?r <- (rule (if x $?))
  =>
  (assert (rule (if 3) (then do else) (while TRUE) (assert (length$ (create$ 1 2)))))
  (add 5)
  (assert (holder (fact (assert (rule (progn$ (create$ a b)) (do-for-fact 1 2) (bind =(+ 1 1)))))))
  (assert-string "(rule (switch off) (if (str-cat a b) then))")
  (eval "(progn (assert (rule (while (- 5 1)))) TRUE)")
  (modify ?r (if TRUE then 1 else 2) (switch 1)))
(defrule show
  (rule (if $?if) (then $?then) (while ?while) (switch ?switch) (assert ?assert) (bind ?bind)
    (progn$ $?progn) (do-for-fact $?do))
  =>
  (printout t ?if ?then " " ?while " " ?switch " " ?assert " " ?bind " " ?progn ?do crlf))
