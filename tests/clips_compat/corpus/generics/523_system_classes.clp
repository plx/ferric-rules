; Every system class can be named, and unrelated ones together.
(defmethod m ((?x INTEGER SYMBOL FACT-ADDRESS)) one)
(defmethod m ((?x NUMBER LEXEME MULTIFIELD ADDRESS INSTANCE)) two)
(defmethod n ((?x INSTANCE-ADDRESS INSTANCE-NAME EXTERNAL-ADDRESS)) three)
(defmethod n ((?x INITIAL-OBJECT PRIMITIVE)) four)
(defmethod o ((?x USER)) five)
(defmethod o ((?x OBJECT)) six)
(defrule r => (printout t (m 1) (m a) (m 1.5) (m "s") (m (create$ a)) crlf))
